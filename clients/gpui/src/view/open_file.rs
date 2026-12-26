//! The one way a file on wheeld's machine opens in another app or shows in Finder (ADR-0068
//! § Opening a file in another app), behind the Files pane's Open and a chat file link's
//! Command-click, card, Open in ▸ and Show in Finder. A file on this Mac's wheeld opens at its own path. One on
//! another machine's is copied to `~/Library/Caches/Wheel/remote/<server>/<path>`, that copy opens,
//! and each save another app makes to it goes back through `PUT /file`. Video and audio there play
//! from a link wheeld signs, so nothing is copied first. A chat link and the Files pane offer Show in
//! Finder for this Mac's files; a plugin's `reveal` action shows a remote file's copy.
//! A hidden check app launches nothing: it records what it would have opened, and still copies
//! and saves back, so a check can write the copy as an app would.
use super::*;
use crate::appkit::workspace;
use crate::chat_links;
use serde_json::{Value, json};
use futures::StreamExt as _;
use std::time::{Duration, SystemTime};

/// Where wheeld finds the file.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum FileAt {
    /// `path` under Files pane `pane`'s folder `root` (absolute on wheeld's machine).
    Pane { pane: String, root: String, path: String },
    /// An absolute path on wheeld's machine.
    Path(String),
}

impl FileAt {
    /// The file's absolute path on wheeld's machine.
    pub(super) fn absolute(&self) -> String {
        match self {
            FileAt::Pane { root, path, .. } => format!("{}/{path}", root.trim_end_matches('/')),
            FileAt::Path(path) => path.clone(),
        }
    }
    fn ask(&self) -> wheel_proto::fetch::Ask {
        match self {
            FileAt::Pane { pane, path, .. } => wheel_proto::fetch::Ask { path: path.clone(), pane: Some(pane.clone()), ..Default::default() },
            FileAt::Path(path) => wheel_proto::fetch::Ask { path: path.clone(), any: true, ..Default::default() },
        }
    }
    /// Where a save of the copy goes: by absolute path, so a save still lands after its Files
    /// pane closes.
    fn put_target(&self) -> String {
        wheel_proto::hosts::file_target(&self.absolute(), None)
    }
}

/// What to do with the file.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum How {
    /// Open it with its default app.
    Default,
    /// Open it with the app bundle at this path.
    App(String),
    Reveal,
}

/// A remote file's copy on this Mac, as the copies record holds it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Copy {
    /// The wheeld the file is on (`Endpoint::server`).
    server: String,
    /// The file on that wheeld, as it was asked for (absolute, or under `~/`).
    #[serde(default)]
    path: String,
    /// Where a save of the copy goes on that wheeld.
    put: String,
    /// The host's version the copy holds.
    version: Option<String>,
    /// The copy's modification time (ns since 1970) and length when it last matched `version`; a
    /// change to either is a save not yet sent back.
    stamp: Option<(u64, u64)>,
    /// A copy or a save is on its way: events meanwhile are this app's own writes or wait for it.
    #[serde(skip)]
    busy: bool,
    /// The host refused a save (its file moved on): the copy keeps its edits, and the person has
    /// been told once.
    #[serde(default)]
    refused: bool,
}

thread_local! {
    /// Every copy of a remote file, by its path on this Mac: one record for every window, kept in
    /// `copies.json` beside the copies, so saves made while Wheel was not running still go back
    /// and are never copied over.
    static COPIES: RefCell<Option<HashMap<String, Copy>>> = RefCell::default();
}

/// The most the copies of remote files may hold in all; past it the oldest copies are deleted.
const CACHE_CAP: u64 = 2 << 30;

/// A `.part` file this old belongs to no copy still running: a copy writes its part continuously.
const STALE_PART: Duration = Duration::from_secs(3600);

/// One copy, as eviction sees it: where it is, when it was made, its length, and whether deleting
/// it would lose something (an unsent save, a refused save, a copy or save on its way).
struct Held {
    local: String,
    made: u64,
    len: u64,
    pinned: bool,
}

/// The copies to delete, oldest first, so the rest fit under `cap`. A pinned copy and `keep` (the
/// copy just made) count toward the total and are never chosen.
fn evict(held: &mut [Held], cap: u64, keep: &str) -> Vec<String> {
    let mut total: u64 = held.iter().map(|h| h.len).sum();
    held.sort_by_key(|h| h.made);
    let mut out = vec![];
    for h in held.iter().filter(|h| !h.pinned && h.local != keep) {
        if total <= cap {
            break;
        }
        total -= h.len;
        out.push(h.local.clone());
    }
    out
}

/// Delete the `.part` files under `dir` that no copy is writing any more.
fn sweep_parts(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            sweep_parts(&path);
        } else if path.extension().is_some_and(|e| e == "part") && meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age > STALE_PART) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Keep the copies under `CACHE_CAP` and drop stale part files; `keep` is the copy just made.
fn sweep_cache(home: &str, keep: &str) {
    sweep_parts(std::path::Path::new(&copies_root(home)));
    with_copies(|copies| {
        let mut held: Vec<Held> = copies.iter().filter_map(|(local, copy)| {
            let (made, len) = stamp(local)?;
            Some(Held { local: local.clone(), made, len, pinned: copy.busy || copy.refused || unsent(local, copy) })
        }).collect();
        for local in evict(&mut held, CACHE_CAP, keep) {
            if std::fs::remove_file(&local).is_ok() {
                copies.remove(&local);
                let mut dir = std::path::Path::new(&local).parent();
                // An emptied folder goes too, up to the server's own.
                while let Some(d) = dir.filter(|d| d.starts_with(copies_root(home)) && *d != std::path::Path::new(&copies_root(home))) {
                    if std::fs::remove_dir(d).is_err() { break }
                    dir = d.parent();
                }
            }
        }
    });
}

fn copies_root(home: &str) -> String {
    format!("{home}/Library/Caches/Wheel/remote")
}

fn record_file() -> String {
    format!("{}/copies.json", copies_root(&std::env::var("HOME").unwrap_or_default()))
}

/// Run `f` on the copies record, read from disk the first time, written back when `f` changed it.
fn with_copies<T>(f: impl FnOnce(&mut HashMap<String, Copy>) -> T) -> T {
    COPIES.with(|cell| {
        let mut cell = cell.borrow_mut();
        let copies = cell.get_or_insert_with(|| {
            let mut read: HashMap<String, Copy> = std::fs::read(record_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            // A copy deleted since (the cache cleared) is forgotten.
            read.retain(|local, _| std::path::Path::new(local).exists());
            read
        });
        let before = copies.clone();
        let out = f(copies);
        if *copies != before
            && let Ok(text) = serde_json::to_vec_pretty(copies)
        {
            let file = record_file();
            let part = format!("{file}.part");
            let _ = std::fs::write(&part, text).and_then(|_| std::fs::rename(&part, &file));
        }
        out
    })
}

/// This window's watch of the copies folder, and what it did, for `/state`.
#[derive(Default)]
pub(super) struct Opened {
    watcher: Option<notify::RecommendedWatcher>,
    /// The last few saves sent back, for `/state`.
    saves: Vec<Value>,
    /// The last signed link opened, which the debug `/state` alone shows, so a check can play it.
    last_stream: Option<String>,
    /// The connection came up: the next frame sends back what was saved meanwhile.
    pub(super) resume: bool,
}

impl Opened {
    pub(super) fn json(&self) -> Value {
        let copies = with_copies(|c| c.iter().map(|(local, c)| json!({"local": local, "server": c.server, "version": c.version, "busy": c.busy, "refused": c.refused})).collect::<Vec<_>>());
        json!({"copies": copies, "saves": self.saves, "last_stream": self.last_stream})
    }
}

/// Where the copy of `absolute`, a file on wheeld `server`'s machine, goes on this Mac. Both
/// names come from that wheeld, so the copy is placed by their plain components only: one that
/// would climb out of the copies folder (`..`) is refused before anything is created.
pub(super) fn cache_path(home: &str, server: &str, absolute: &str) -> Result<String, String> {
    use std::path::Component;
    let plain = |name: &str| -> Option<Vec<String>> {
        std::path::Path::new(name)
            .components()
            .filter(|part| !matches!(part, Component::RootDir | Component::CurDir))
            .map(|part| match part {
                Component::Normal(part) => part.to_str().map(str::to_owned),
                _ => None,
            })
            .collect()
    };
    let refused = || format!("{absolute} on server {server} is not a path a copy can be kept under");
    let (folder, file) = (plain(server).ok_or_else(refused)?, plain(absolute).ok_or_else(refused)?);
    if folder.len() != 1 || file.is_empty() {
        return Err(refused());
    }
    Ok(format!("{}/{}/{}", copies_root(home), folder[0], file.join("/")))
}

/// The notice for a copy whose save its host refused, with the two ways out of it, and why the
/// last answer to it failed when one did.
fn refused_notice(local: &str, failed: Option<&str>) -> crate::toasts::Toast {
    use crate::toasts::{Act, Action, Level, Toast};
    let name = local.rsplit('/').next().unwrap_or(local);
    let mut text = format!("{name} changed on its host since it was copied, so your save stayed on this Mac, at {local}.");
    if let Some(failed) = failed {
        text.push_str(&format!(" {failed}."));
    }
    Toast {
        actions: vec![
            Action { id: "keep-mine".into(), title: "Keep Mine".into(), act: Act::KeepMacCopy(local.to_owned()) },
            Action { id: "take-theirs".into(), title: "Take Theirs".into(), act: Act::TakeHostCopy(local.to_owned()) },
        ],
        ..Toast::posted(format!("save-back:{local}"), Level::Error, text, None)
    }
}

/// A file's modification time (ns since 1970) and length.
pub(super) fn stamp(path: &str) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let at = meta.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Some((at.as_nanos() as u64, meta.len()))
}

/// Whether copy `local` holds a save the host has not had.
fn unsent(local: &str, copy: &Copy) -> bool {
    copy.stamp.is_some() && stamp(local).is_some_and(|now| Some(now) != copy.stamp)
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

impl Client {
    /// Do `how` with `held`, writing what it did to `record`: `opened` (`system`, `reveal`, `copy`
    /// or `stream`), `url`, `app`, `skipped` for a hidden app, `refused` with the reason. A copy or a
    /// stream finishes later and logs `open file: …`.
    pub(super) fn open_wheeld_file(&mut self, held: FileAt, how: How, record: &mut Value, cx: &mut Context<Self>) {
        let absolute = held.absolute();
        if !self.daemon_is_remote() {
            let path = chat_links::expand_home(&absolute);
            self.open_on_mac(&path, &how, record, cx);
            return;
        }
        record["remote"] = json!(true);
        if chat_links::runs_when_opened(&absolute) {
            record["refused"] = json!("opening it would run it");
            // Finder was asked for and nothing will show, so the person is told.
            if how == How::Reveal {
                self.open_failed(&absolute, "macOS runs this kind of file when it is opened, so it is not copied to this Mac");
            }
            return;
        }
        let streams = crate::appkit::quick_look::file_type(&extension(&absolute)).is_some_and(|t| t.streams);
        // macOS's players trust only the certificates it does: a pinned wheeld's video is copied.
        if streams && how != How::Reveal && self.endpoint.pin().is_none() {
            record["opened"] = json!("stream");
            self.stream(held, how, cx);
        } else {
            record["opened"] = json!("copy");
            self.copy_to_mac(held, move |this, copied, cx| match copied {
                Ok((local, _)) => {
                    let mut record = json!({"file": local});
                    this.open_on_mac(&local, &how, &mut record, cx);
                    this.log(format!("open file: {record}"));
                }
                Err(error) => this.open_failed(&absolute, &format!("could not copy it to this Mac: {error}")),
            }, cx);
        }
    }

    /// Tell the person `absolute` did not open, and why.
    fn open_failed(&mut self, absolute: &str, why: &str) {
        self.log(format!("open file: {absolute} not opened: {why}"));
        let name = absolute.rsplit('/').next().unwrap_or(absolute);
        self.post(crate::toasts::Toast::posted(format!("open-file:{absolute}"), crate::toasts::Level::Error, format!("{name} did not open: {why}."), None));
    }

    /// Do `how` with `path`, a file on this Mac.
    fn open_on_mac(&mut self, path: &str, how: &How, record: &mut Value, cx: &mut Context<Self>) {
        // Opening an app or a script runs it: Finder shows it instead.
        let reveal = *how == How::Reveal || (*how == How::Default && chat_links::runs_when_opened(path));
        record["opened"] = json!(if reveal { "reveal" } else { "system" });
        record["url"] = json!(if reveal { path.to_owned() } else { chat_links::file_url(path, None) });
        if let How::App(app) = how {
            record["app_path"] = json!(app);
        }
        record["skipped"] = json!(self.hidden);
        if self.hidden {
            return;
        }
        match how {
            _ if reveal => cx.reveal_path(std::path::Path::new(path)),
            How::App(app) => workspace::open_with(path, app),
            _ => cx.open_url(&chat_links::file_url(path, None)),
        }
    }

    /// Ask wheeld to sign a link to `held` and open it with `how`'s app, or the type's default.
    fn stream(&mut self, held: FileAt, how: How, cx: &mut Context<Self>) {
        let endpoint = self.endpoint.clone();
        let ask = held.ask();
        let (done, answer) = futures::channel::oneshot::channel();
        std::thread::spawn(move || done.send(endpoint.link(&ask)));
        let base = self.endpoint.http_base();
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, _| {
                let reply = match answer {
                    Ok(reply) if reply.status == 200 => reply,
                    Ok(reply) => return this.open_failed(&held.absolute(), &format!("its host gave no link to it: {} ({})", reply.error(), reply.status)),
                    Err(error) => return this.open_failed(&held.absolute(), &format!("its host gave no link to it: {error}")),
                };
                let url = format!("{base}{}", String::from_utf8_lossy(&reply.body).trim());
                let app = match &how {
                    How::App(app) => Some(app.clone()),
                    _ => workspace::default_app_for(&extension(&held.absolute())),
                };
                // The link itself opens the file with no token, so only its path is logged.
                let shown = url.split("/file/link/").next().unwrap_or_default();
                let record = json!({"file": held.absolute(), "opened": "stream", "url": format!("{shown}/file/link/…"), "app_path": app, "skipped": this.hidden});
                if !this.hidden {
                    match &app {
                        Some(app) => workspace::open_url_with(&url, app),
                        None => workspace::open_url_with(&url, ""),
                    }
                }
                this.log(format!("open file: {record}"));
                this.files.opened.last_stream = Some(url);
            });
        })
        .detach();
    }

    /// Put `held`, a file on another machine's wheeld, on this Mac, then `then` with the copy's
    /// path and whether it holds the host's version. A copy already holding the host's version is
    /// not read again, and a copy holding a save the host has not had is never read over: that
    /// save is sent back and `then` gets the copy as it is, marked as not the host's.
    /// The copy is watched, and each save to it goes back to the host.
    pub(super) fn copy_to_mac(&mut self, held: FileAt, then: impl FnOnce(&mut Self, Result<(String, bool), String>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let home = std::env::var("HOME").unwrap_or_default();
        let server = self.endpoint.server().to_owned();
        let local = match cache_path(&home, &server, &held.absolute()) {
            Ok(local) => local,
            Err(why) => return then(self, Err(why), cx),
        };
        self.watch_copies(&home, cx);
        let (busy, keep, refused, had) = with_copies(|copies| {
            let copy = copies.entry(local.clone()).or_insert_with(|| Copy { server: server.clone(), ..Default::default() });
            copy.put = held.put_target();
            copy.path = held.absolute();
            let keep = unsent(&local, copy) || copy.refused;
            let busy = copy.busy;
            if !busy && !keep {
                copy.busy = true;
            }
            (busy, keep, copy.refused, copy.version.clone().filter(|_| copy.stamp.is_some()))
        });
        // Each Open of a refused copy offers the way out again, in case its notice was closed.
        if refused {
            self.post(refused_notice(&local, None));
        }
        if keep {
            self.save_back(&local, cx);
            return then(self, Ok((local, false)), cx);
        }
        if busy {
            return then(self, Err("a copy or a save of it is on its way".into()), cx);
        }
        // The copy is renamed into place only over the file as it is now: a save made while it
        // downloads stays, and is sent back.
        let before = stamp(&local);
        let (endpoint, ask, target) = (self.endpoint.clone(), held.ask(), local.clone());
        let (done, answer) = futures::channel::oneshot::channel();
        std::thread::spawn(move || done.send(wheel_gpui_core::files::copy_in_ranges(&|ask| endpoint.fetch(ask), ask, had.as_deref(), &target, &|| stamp(&target) == before)));
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, cx| {
                let answer = with_copies(|copies| {
                    let copy = copies.get_mut(&local)?;
                    copy.busy = false;
                    Some(answer.map(|version| {
                        copy.version = version;
                        copy.stamp = stamp(&local);
                        (local.clone(), true)
                    }))
                });
                let Some(answer) = answer else { return };
                if answer.is_ok() {
                    sweep_cache(&std::env::var("HOME").unwrap_or_default(), &local);
                }
                // A save made while the copy downloaded goes back now.
                this.save_back(&local, cx);
                then(this, answer, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Watch the copies folder once per window: a change to a copy sends it back. A window that
    /// connects sends back what was saved while nothing sent it (Wheel not running, the
    /// connection down).
    pub(super) fn watch_copies(&mut self, home: &str, cx: &mut Context<Self>) {
        use notify::Watcher as _;
        if self.files.opened.watcher.is_none() {
            let root = copies_root(home);
            if let Err(e) = std::fs::create_dir_all(&root) {
                return self.log(format!("open file: {root}: {e}"));
            }
            let (changed, mut heard) = futures::channel::mpsc::unbounded::<String>();
            let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                for path in event.map(|e| e.paths).unwrap_or_default() {
                    let _ = changed.unbounded_send(path.to_string_lossy().into_owned());
                }
            });
            let mut watcher = match watcher {
                Ok(watcher) => watcher,
                Err(e) => return self.log(format!("open file: watching {root}: {e}")),
            };
            if let Err(e) = watcher.watch(std::path::Path::new(&root), notify::RecursiveMode::Recursive) {
                return self.log(format!("open file: watching {root}: {e}"));
            }
            self.files.opened.watcher = Some(watcher);
            // Part files a killed copy left, and copies past the cap from earlier runs.
            sweep_cache(home, "");
            cx.spawn(async move |this, cx| {
                while let Some(first) = heard.next().await {
                    // An app's save is several writes: wait for them to settle, then look once.
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                    let mut paths = HashSet::from([first]);
                    while let Ok(path) = heard.try_recv() {
                        paths.insert(path);
                    }
                    let Ok(()) = this.update(cx, |this, cx| {
                        for path in paths {
                            this.save_back(&path, cx);
                        }
                    }) else { return };
                }
            })
            .detach();
        }
        let server = self.endpoint.server().to_owned();
        let waiting: Vec<String> = with_copies(|copies| copies.iter().filter(|(local, c)| c.server == server && unsent(local, c)).map(|(local, _)| local.clone()).collect());
        for local in waiting {
            self.save_back(&local, cx);
        }
    }

    /// This window's connection came up: a remote wheeld's copies saved meanwhile go back.
    pub(super) fn copies_reconnected(&mut self, cx: &mut Context<Self>) {
        let server = self.endpoint.server().to_owned();
        if self.daemon_is_remote() && with_copies(|copies| copies.values().any(|c| c.server == server)) {
            let home = std::env::var("HOME").unwrap_or_default();
            self.watch_copies(&home, cx);
        }
    }

    /// Send copy `path` back to its host when it holds a save the host has not had, through this
    /// window's connection when the copy is from its wheeld (another window on that wheeld sends
    /// it otherwise).
    fn save_back(&mut self, path: &str, cx: &mut Context<Self>) {
        // FSEvents names the path as the disk has it (a folder's case, /private), so both sides
        // are compared as real paths.
        let real = |p: &str| std::fs::canonicalize(p).ok();
        let Some(heard) = real(path) else { return };
        let server = self.endpoint.server().to_owned();
        let remote = self.daemon_is_remote();
        let taken = with_copies(|copies| {
            let (key, copy) = copies.iter_mut().find(|(k, _)| real(k).as_ref() == Some(&heard))?;
            // A save heard while another is on its way is sent when that one is answered.
            if copy.busy || copy.refused || copy.server != server || !remote || !unsent(key, copy) {
                return None;
            }
            copy.busy = true;
            Some((key.clone(), copy.put.clone(), copy.version.clone()))
        });
        let Some((key, put, version)) = taken else { return };
        let now = stamp(&key);
        let Ok(body) = std::fs::read(&key) else {
            return with_copies(|copies| copies.get_mut(&key).map(|c| c.busy = false)).unwrap_or(());
        };
        let write = wheel_proto::fetch::Put { target: put, if_match: version, body };
        let endpoint = self.endpoint.clone();
        let (done, answer) = futures::channel::oneshot::channel();
        std::thread::spawn(move || done.send(endpoint.put(write)));
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, cx| {
                let (record, again, refused, saved) = with_copies(|copies| {
                    let Some(copy) = copies.get_mut(&key) else { return (Value::Null, false, false, None) };
                    copy.busy = false;
                    match answer {
                        Ok(reply) if (200..300).contains(&reply.status) => {
                            copy.version = reply.etag.clone();
                            copy.stamp = now;
                            (json!({"local": key, "saved": true, "version": reply.etag}), true, false, Some(copy.path.clone()))
                        }
                        // The host's file moved on since the copy was made: the copy keeps its
                        // edits, nothing more is sent, and a later Open opens this copy.
                        Ok(reply) if reply.status == 412 => {
                            copy.refused = true;
                            (json!({"local": key, "saved": false, "status": 412, "error": reply.error()}), false, true, None)
                        }
                        // The next save, Open or connection sends it again.
                        Ok(reply) => (json!({"local": key, "saved": false, "status": reply.status, "error": reply.error()}), false, false, None),
                        Err(error) => (json!({"local": key, "saved": false, "error": error}), false, false, None),
                    }
                });
                if record.is_null() {
                    return;
                }
                this.log(format!("open file: save back {record}"));
                // The host holds the copy's text now: a pane that kept the copy back for its unsent edits
                // (Keep Mine's) copies the host's file anew.
                if let Some(path) = saved {
                    this.files_copy_replaced(&path);
                }
                if refused {
                    this.post(refused_notice(&key, None));
                }
                let saves = &mut this.files.opened.saves;
                saves.push(record);
                let extra = saves.len().saturating_sub(8);
                saves.drain(..extra);
                if again {
                    this.save_back(&key, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The refused copy `local`'s Take Theirs: the Mac's edits go, and the host's version is
    /// copied over them. Every Files pane showing the file looks again.
    pub(super) fn take_host_copy(&mut self, local: &str, cx: &mut Context<Self>) {
        let Some(absolute) = self.refused_copy(local) else { return };
        self.remove_toast(&format!("save-back:{local}"));
        // The record as refused, put back when the host's version cannot be read, so the edits
        // stay tracked and the notice can be answered again.
        let refused = with_copies(|copies| {
            let copy = copies.get_mut(local)?;
            let was = copy.clone();
            *copy = Copy { server: copy.server.clone(), path: copy.path.clone(), put: copy.put.clone(), ..Default::default() };
            Some(was)
        });
        let held = FileAt::Path(absolute.clone());
        let local = local.to_owned();
        self.copy_to_mac(held, move |this, copied, _| {
            let record = match &copied {
                Ok((local, _)) => json!({"local": local, "took": "theirs"}),
                Err(error) => json!({"local": local, "took": "theirs", "error": error}),
            };
            this.log(format!("open file: refused copy {record}"));
            if let Err(error) = copied {
                with_copies(|copies| {
                    if let (Some(copy), Some(was)) = (copies.get_mut(&local), refused) {
                        *copy = Copy { busy: false, ..was };
                    }
                });
                return this.post(refused_notice(&local, Some(&format!("Take Theirs failed: {error}"))));
            }
            this.files_copy_replaced(&absolute);
        }, cx);
    }

    /// The refused copy `local`'s Keep Mine: the copy is sent over the host's file as it is now,
    /// and every Files pane showing the file looks again.
    pub(super) fn keep_mac_copy(&mut self, local: &str, cx: &mut Context<Self>) {
        let Some(absolute) = self.refused_copy(local) else { return };
        self.remove_toast(&format!("save-back:{local}"));
        let endpoint = self.endpoint.clone();
        let ask = FileAt::Path(absolute.clone()).ask();
        let (done, answer) = futures::channel::oneshot::channel();
        std::thread::spawn(move || done.send(host_version(&|ask| endpoint.fetch(ask), ask)));
        let local = local.to_owned();
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, cx| {
                match answer {
                    // The host's version now is the one the save writes over; a write the host
                    // takes after this read is refused again.
                    Ok(version) => {
                        with_copies(|copies| {
                            if let Some(copy) = copies.get_mut(&local) {
                                copy.refused = false;
                                copy.version = version;
                            }
                        });
                        this.log(format!("open file: refused copy {}", json!({"local": local, "took": "mine"})));
                        this.save_back(&local, cx);
                    }
                    Err(error) => {
                        this.log(format!("open file: refused copy {}", json!({"local": local, "took": "mine", "error": error})));
                        this.post(refused_notice(&local, Some(&format!("Keep Mine failed: {error}"))));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The host path of `local`, a copy of this window's wheeld's file whose save was refused.
    fn refused_copy(&mut self, local: &str) -> Option<String> {
        let server = self.endpoint.server().to_owned();
        let remote = self.daemon_is_remote();
        let absolute = with_copies(|copies| copies.get(local).filter(|c| remote && c.refused && !c.busy && c.server == server && !c.path.is_empty()).map(|c| c.path.clone()));
        if absolute.is_none() {
            self.log(format!("open file: refused copy {local} is not this window's to answer"));
        }
        absolute
    }
}

/// The version of the file `ask` names on its host now, read as its first byte (an empty file has
/// none, so it is read whole).
fn host_version(fetch: &dyn Fn(&wheel_proto::fetch::Ask) -> Result<wheel_proto::fetch::Reply, String>, ask: wheel_proto::fetch::Ask) -> Result<Option<String>, String> {
    let reply = match fetch(&wheel_proto::fetch::Ask { range: Some((0, 0)), ..ask.clone() })? {
        reply if reply.status == 416 => fetch(&ask)?,
        reply => reply,
    };
    match reply.status {
        200 | 206 => Ok(reply.etag),
        // A save back writes only a file the host still has, so a gone file has no way back.
        404 => Err("the file is gone from its host".into()),
        status => Err(format!("{} ({status})", reply.error())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_lands_under_its_server_at_its_absolute_path() {
        let root = "/Users/me/Library/Caches/Wheel/remote";
        assert_eq!(cache_path("/Users/me", "abc", "/home/pierce/a b.txt").unwrap(), format!("{root}/abc/home/pierce/a b.txt"));
        assert_eq!(cache_path("/Users/me", "abc", "/home//pierce/./a.txt").unwrap(), format!("{root}/abc/home/pierce/a.txt"));
        // A wheeld cannot name a place outside the copies folder, by the file or by its own id.
        for (server, file) in [
            ("abc", "/x/../../../../../LaunchAgents/evil.plist"),
            ("abc", "/home/../a"),
            ("abc", "/"),
            ("abc", ""),
            ("..", "/home/a"),
            ("a/b", "/home/a"),
            ("../../LaunchAgents", "/evil.plist"),
            ("", "/home/a"),
        ] {
            assert!(cache_path("/Users/me", server, file).is_err(), "{server:?} {file:?}");
        }
        let held = FileAt::Pane { pane: "p1".into(), root: "/srv/proj/".into(), path: "src/a.rs".into() };
        assert_eq!(held.absolute(), "/srv/proj/src/a.rs");
        assert_eq!(held.put_target(), "/file?path=%2Fsrv%2Fproj%2Fsrc%2Fa.rs");
        assert!(FileAt::Path("/x/y.txt".into()).ask().any, "a path outside a Files pane asks for any file");
    }

    #[test]
    fn the_oldest_unpinned_copies_go_until_the_rest_fit() {
        let held = |local: &str, made, len, pinned| Held { local: local.into(), made, len, pinned };
        let mut all = vec![held("new", 30, 40, false), held("old", 10, 40, false), held("mid", 20, 40, false), held("edited", 5, 40, true)];
        assert_eq!(evict(&mut all, 100, "new"), ["old", "mid"], "the pinned copy stays and the oldest others go first");
        let mut all = vec![held("a", 1, 40, false), held("b", 2, 40, false)];
        assert!(evict(&mut all, 100, "b").is_empty(), "under the cap nothing goes");
        let mut all = vec![held("a", 1, 90, false), held("b", 2, 90, false)];
        assert_eq!(evict(&mut all, 100, "a"), ["b"].map(String::from), "the copy just made is kept even when it is the oldest");
    }

    #[test]
    fn a_stale_part_file_is_swept_and_a_fresh_one_and_a_copy_stay() {
        let dir = std::env::temp_dir().join(format!("wheel-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("srv")).unwrap();
        let (stale, fresh, copy) = (dir.join("srv/a.0.part"), dir.join("srv/b.1.part"), dir.join("srv/c.txt"));
        for f in [&stale, &fresh, &copy] {
            std::fs::write(f, b"x").unwrap();
        }
        let old = std::fs::File::options().write(true).open(&stale).unwrap();
        old.set_modified(SystemTime::now() - STALE_PART - Duration::from_secs(60)).unwrap();
        sweep_parts(&dir);
        assert!(!stale.exists() && fresh.exists() && copy.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_host_version_is_read_from_one_byte_and_a_gone_file_is_an_error() {
        use wheel_proto::fetch::{Ask, Reply};
        let reply = |status, etag: Option<&str>| Reply { status, path: None, mime: None, etag: etag.map(str::to_owned), total: None, body: b"why".to_vec() };
        let ask = Ask { path: "~/a.txt".into(), any: true, ..Default::default() };
        let asked = RefCell::new(vec![]);
        let fetch = |answers: Vec<Reply>| {
            let (answers, asked) = (RefCell::new(answers), &asked);
            move |a: &Ask| { asked.borrow_mut().push(a.range); Ok(answers.borrow_mut().remove(0)) }
        };
        assert_eq!(host_version(&fetch(vec![reply(206, Some("v2"))]), ask.clone()), Ok(Some("v2".into())));
        assert_eq!(asked.borrow().as_slice(), [Some((0, 0))]);
        assert_eq!(host_version(&fetch(vec![reply(416, None), reply(200, Some("empty"))]), ask.clone()), Ok(Some("empty".into())), "an empty file is read whole");
        assert_eq!(host_version(&fetch(vec![reply(404, None)]), ask.clone()), Err("the file is gone from its host".into()));
        assert!(host_version(&fetch(vec![reply(403, None)]), ask).is_err());
    }
}
