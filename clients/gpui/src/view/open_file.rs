//! The one way a file on wheeld's machine opens in another app or shows in Finder (ADR-0068
//! § Opening a file in another app), behind the Files pane's Open and a chat file link's click,
//! card, Open in ▸ and Show in Finder. A file on this Mac's wheeld opens at its own path. One on
//! another machine's is copied to `~/Library/Caches/Wheel/remote/<server>/<path>`, that copy opens,
//! and each save another app makes to it goes back through `PUT /file`. Video and audio there play
//! from a link wheeld signs, so nothing is copied first. Show in Finder is for this Mac's files.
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

/// Where the copy of `absolute`, a file on wheeld `server`'s machine, goes on this Mac.
pub(super) fn cache_path(home: &str, server: &str, absolute: &str) -> String {
    format!("{}/{}/{}", copies_root(home), server.replace('/', "_"), absolute.trim_start_matches('/'))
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
        if how == How::Reveal {
            record["refused"] = json!("the file is on another machine");
            return;
        }
        if chat_links::runs_when_opened(&absolute) {
            record["refused"] = json!("opening it would run it");
            return;
        }
        let streams = crate::appkit::quick_look::file_type(&extension(&absolute)).is_some_and(|t| t.streams);
        // macOS's players trust only the certificates it does: a pinned wheeld's video is copied.
        if streams && self.endpoint.pin().is_none() {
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
        let local = cache_path(&home, &server, &held.absolute());
        self.watch_copies(&home, cx);
        let (busy, keep, had) = with_copies(|copies| {
            let copy = copies.entry(local.clone()).or_insert_with(|| Copy { server: server.clone(), ..Default::default() });
            copy.put = held.put_target();
            let keep = unsent(&local, copy) || copy.refused;
            let busy = copy.busy;
            if !busy && !keep {
                copy.busy = true;
            }
            (busy, keep, copy.version.clone().filter(|_| copy.stamp.is_some()))
        });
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
        std::thread::spawn(move || done.send(super::files::copy_in_ranges(&|ask| endpoint.fetch(ask), ask, had.as_deref(), &target, &|| stamp(&target) == before)));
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
                let (record, again, refused) = with_copies(|copies| {
                    let Some(copy) = copies.get_mut(&key) else { return (Value::Null, false, false) };
                    copy.busy = false;
                    match answer {
                        Ok(reply) if (200..300).contains(&reply.status) => {
                            copy.version = reply.etag.clone();
                            copy.stamp = now;
                            (json!({"local": key, "saved": true, "version": reply.etag}), true, false)
                        }
                        // The host's file moved on since the copy was made: the copy keeps its
                        // edits, nothing more is sent, and a later Open opens this copy.
                        Ok(reply) if reply.status == 412 => {
                            copy.refused = true;
                            (json!({"local": key, "saved": false, "status": 412, "error": reply.error()}), false, true)
                        }
                        // The next save, Open or connection sends it again.
                        Ok(reply) => (json!({"local": key, "saved": false, "status": reply.status, "error": reply.error()}), false, false),
                        Err(error) => (json!({"local": key, "saved": false, "error": error}), false, false),
                    }
                });
                if record.is_null() {
                    return;
                }
                this.log(format!("open file: save back {record}"));
                if refused {
                    let name = key.rsplit('/').next().unwrap_or(&key);
                    let text = format!("{name} changed on its host since it was copied, so your save stayed on this Mac, at {key}.");
                    this.post(crate::toasts::Toast::posted(format!("save-back:{key}"), crate::toasts::Level::Error, text, None));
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_lands_under_its_server_at_its_absolute_path() {
        assert_eq!(cache_path("/Users/me", "abc", "/home/pierce/a b.txt"), "/Users/me/Library/Caches/Wheel/remote/abc/home/pierce/a b.txt");
        let held = FileAt::Pane { pane: "p1".into(), root: "/srv/proj/".into(), path: "src/a.rs".into() };
        assert_eq!(held.absolute(), "/srv/proj/src/a.rs");
        assert_eq!(held.put_target(), "/file?path=%2Fsrv%2Fproj%2Fsrc%2Fa.rs");
        assert!(FileAt::Path("/x/y.txt".into()).ask().any, "a path outside a Files pane asks for any file");
    }
}
