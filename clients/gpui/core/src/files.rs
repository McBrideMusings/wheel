//! The Files pane's model (ADR-0068), the same on the Mac and the iPhone: a folder's listings and
//! which folders are open, and the open file's read, save and conflict steps. wheeld lists,
//! watches, reads and writes the files; a client holds the text it read in an editor and saves
//! the whole text back with the version it read, so a save never overwrites a write it has not
//! seen. Each client draws these and owns its editor; the steps here take what the editor holds.
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;
use wheel_proto::fetch::{Ask, Put, Reply};
use wheel_proto::{FsEntry, FsKind};

/// A text file larger than this opens read-only, showing this much of it.
pub const TEXT_MOST: u64 = 10 * 1024 * 1024;
/// A NUL byte in this much of the start of a file makes it binary.
const BINARY_PEEK: usize = 8 * 1024;
/// What the chat draws as a picture.
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
const MARKDOWN: &[&str] = &["md", "markdown", "mdx"];
/// What one read of a copy asks for at most, so a large file never sits whole in memory.
pub const COPY_CHUNK: u64 = 8 * 1024 * 1024;

/// What the viewer shows of the open file.
#[derive(Clone, Debug, PartialEq)]
pub enum Shows {
    Loading,
    Text,
    Markdown,
    Image,
    /// Read as bytes that are not text: the client picks its preview or the card next.
    Binary,
    QuickLook,
    /// The name, size, type and date card, for a file the preview cannot show.
    Card,
    Failed(String),
}

impl Shows {
    pub fn name(&self) -> &'static str {
        match self {
            Shows::Loading => "loading",
            Shows::Text => "text",
            Shows::Markdown => "markdown",
            Shows::Image => "image",
            Shows::Binary => "binary",
            Shows::QuickLook => "quicklook",
            Shows::Card => "card",
            Shows::Failed(_) => "failed",
        }
    }
}

/// The version on disk that arrived while the editor held unsaved edits.
pub struct Theirs {
    pub text: String,
    pub etag: Option<String>,
    /// The file's whole length, which `text` stops short of past the cap.
    pub total: u64,
}

/// One Files pane's folder: what wheeld listed of it and which folders are open.
pub struct Folder {
    pub root: String,
    /// The pane may change its folder: it shows the path bar.
    pub free: bool,
    /// A one-file pane's file, relative to `root`.
    pub file: Option<String>,
    /// The connection `fs_watch` and the first listing were sent on.
    pub watched: Option<u64>,
    /// Each listed folder's entries, by its path relative to `root` (`""` for `root`).
    pub listings: HashMap<String, Vec<FsEntry>>,
    /// Why a folder could not be listed.
    pub errors: HashMap<String, String>,
    /// Why wheeld refused the folder the path bar asked for.
    pub path_error: Option<String>,
    pub expanded: BTreeSet<String>,
}

/// One line of the tree as a list: a folder, a file, or a folder's empty, loading or failed line.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub kind: RowKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    Folder { open: bool },
    File { size: u64 },
    /// Neither a file nor a folder (a socket, a device): shown, never opened.
    Other,
    /// "Empty", "Loading…" or why the folder could not be listed.
    Note,
}

impl Folder {
    pub fn new(root: String, free: bool, file: Option<String>) -> Self {
        Folder { root, free, file, watched: None, listings: HashMap::new(), errors: HashMap::new(), path_error: None, expanded: BTreeSet::new() }
    }

    /// wheeld's answer to `fs_list` for `path`.
    pub fn listed(&mut self, path: &str, entries: &[FsEntry], error: Option<&str>) {
        match error {
            Some(error) => {
                self.errors.insert(path.to_owned(), error.to_owned());
                self.listings.remove(path);
            }
            None => {
                self.errors.remove(path);
                self.listings.insert(path.to_owned(), entries.to_vec());
            }
        }
    }

    /// The listed folders a change to `paths` touches, to list again.
    pub fn touched(&self, paths: &[String]) -> BTreeSet<String> {
        paths.iter().flat_map(|path| [parent(path), path.as_str()]).filter(|dir| self.listings.contains_key(*dir)).map(str::to_owned).collect()
    }

    /// Open or close the folder `path`. Returns whether it is open now and has no listing yet.
    pub fn toggle(&mut self, path: &str) -> (bool, bool) {
        let open = !self.expanded.remove(path);
        if open {
            self.expanded.insert(path.to_owned());
        }
        (open, open && !self.listings.contains_key(path))
    }

    /// The size the listing gives `path`, or 0 when its folder is not listed.
    pub fn size_of(&self, path: &str) -> u64 {
        self.listings.get(parent(path)).and_then(|l| l.iter().find(|e| e.name == name_of(path))).map_or(0, |e| e.size)
    }

    /// `dir`'s entries in the tree's order: folders first, each group as wheeld sorted it, with
    /// dot-entries at the end of their group.
    pub fn sorted(&self, dir: &str) -> Vec<&FsEntry> {
        let mut entries: Vec<&FsEntry> = self.listings.get(dir).map(|l| l.iter().collect()).unwrap_or_default();
        entries.sort_by_key(|e| (e.kind != FsKind::Dir, e.name.starts_with('.')));
        entries
    }

    /// The tree as the lines a list shows: each open folder's entries under it, one deeper.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = vec![];
        self.rows_in("", 0, &mut rows);
        rows
    }

    fn rows_in(&self, dir: &str, depth: usize, rows: &mut Vec<Row>) {
        for e in self.sorted(dir) {
            let path = join(dir, &e.name);
            if e.kind != FsKind::Dir {
                let kind = if e.kind == FsKind::File { RowKind::File { size: e.size } } else { RowKind::Other };
                rows.push(Row { path, name: e.name.clone(), depth, kind });
                continue;
            }
            let open = self.expanded.contains(&path);
            rows.push(Row { path: path.clone(), name: e.name.clone(), depth, kind: RowKind::Folder { open } });
            if !open {
                continue;
            }
            let note = match (self.listings.get(&path), self.errors.get(&path)) {
                (Some(list), _) if list.is_empty() => Some("Empty".to_owned()),
                (Some(_), _) => None,
                (None, Some(error)) => Some(error.clone()),
                (None, None) => Some("Loading…".to_owned()),
            };
            match note {
                Some(name) => rows.push(Row { path: format!("{path}/\u{0}note"), name, depth: depth + 1, kind: RowKind::Note }),
                None => self.rows_in(&path, depth + 1, rows),
            }
        }
    }
}

/// The open file: what was read, the version it is, and where a save or a read stands.
pub struct Doc {
    /// Relative to the pane's folder.
    pub path: String,
    pub size: u64,
    pub shows: Shows,
    pub language: String,
    /// Text for the editor, put into it on the next frame.
    pub pending: Option<String>,
    /// The text last read or saved, and its version.
    pub saved: String,
    pub etag: Option<String>,
    pub dirty: bool,
    pub read_only: bool,
    /// A line over the viewer: a cut-short file, a failed save.
    pub note: Option<String>,
    pub conflict: Option<Theirs>,
    /// The diff of the editor's text against theirs, shown in place of the editor; its text is
    /// None until made, and again after either side changes.
    pub diff: Option<Option<String>>,
    /// A Markdown file shows its source in the editor instead of drawn.
    pub source: bool,
    pub saving: bool,
    /// A file asked for while this one had unsaved edits, opened when they are discarded.
    pub asked: Option<String>,
    /// A read or a save is on its way, so a change event asks again after it.
    pub reading: bool,
    pub asked_again: bool,
    /// When the open was asked, and how long the read took.
    pub started: Instant,
    pub read_ms: Option<u128>,
}

/// What a read of the file again changed for the client's editor.
pub struct Reread {
    /// The line for the log, when anything happened.
    pub line: Option<String>,
    /// The file is no longer text: the editor goes.
    pub drop_editor: bool,
}

impl Doc {
    pub fn new(path: &str, size: u64) -> Self {
        let extension = extension(path);
        Doc {
            path: path.to_owned(),
            size,
            shows: Shows::Loading,
            language: if extension.is_empty() { "text".into() } else { extension },
            pending: None,
            saved: String::new(),
            etag: None,
            dirty: false,
            read_only: false,
            note: None,
            conflict: None,
            diff: None,
            source: false,
            saving: false,
            asked: None,
            reading: true,
            asked_again: false,
            started: Instant::now(),
            read_ms: None,
        }
    }

    /// The read that opens the file: no further than the cap, since the reply's total says
    /// whether the file is longer.
    pub fn first_read(&self, pane: &str) -> Ask {
        Ask { path: self.path.clone(), pane: Some(pane.to_owned()), range: Some((0, TEXT_MOST - 1)), ..Default::default() }
    }

    /// The read after a change on disk, unless the disk still holds the version held; None while
    /// a read or a save is on its way, which asks again once it ends.
    pub fn reread(&mut self, pane: &str) -> Option<Ask> {
        if self.reading || self.saving {
            self.asked_again = true;
            return None;
        }
        self.reading = true;
        Some(Ask { unless: self.etag.clone(), ..self.first_read(pane) })
    }

    /// A read or save ended: whether a change that arrived during it asks again now.
    pub fn due(&mut self) -> bool {
        !self.reading && !self.saving && std::mem::take(&mut self.asked_again)
    }

    /// A dropped connection never answers its reads and saves: they are asked again on the new one.
    pub fn reconnected(&mut self) {
        if self.reading || self.saving {
            self.reading = false;
            self.saving = false;
            self.asked_again = true;
        }
    }

    /// Hold `total`, the file's length: a file longer than the cap was read only in part, so it is
    /// read-only and a save never cuts it to what was read.
    pub fn cap(&mut self, total: u64) {
        let was = std::mem::replace(&mut self.read_only, total > TEXT_MOST);
        self.size = total;
        if self.read_only {
            self.note = Some(format!("Read-only: showing the first {} MB of {:.1} MB", TEXT_MOST / (1024 * 1024), total as f64 / (1024. * 1024.)));
        } else if was {
            self.note = None;
        }
    }

    /// Whether the editor is what the viewer shows now.
    pub fn editing(&self) -> bool {
        self.diff.is_none() && (self.shows == Shows::Text || (self.shows == Shows::Markdown && self.source))
    }

    /// Whether the open file is kept while `path` is asked for: unsaved edits are never thrown
    /// away by a click, so the person saves or discards them first. Returns the log line.
    pub fn hold_for(&mut self, path: &str) -> Option<String> {
        if !self.dirty {
            return None;
        }
        self.asked = Some(path.to_owned());
        self.note = Some(format!("{} has unsaved edits. Save them, or discard them to open {}.", self.path, name_of(path)));
        Some(format!("open {path} held: {} has unsaved edits", self.path))
    }

    /// Whether a change to `paths` is a change to this file.
    pub fn changed_by(&self, paths: &[String]) -> bool {
        paths.iter().any(|c| *c == self.path || c.is_empty())
    }

    /// The answer to the first read. Returns the log line.
    pub fn read(&mut self, answer: Result<Reply, String>) -> String {
        let path = self.path.clone();
        self.reading = false;
        self.read_ms = Some(self.started.elapsed().as_millis());
        let reply = match answer {
            Ok(reply) if matches!(reply.status, 200 | 206) => reply,
            Ok(reply) => {
                self.shows = Shows::Failed(format!("{} ({})", reply.error(), reply.status));
                return format!("read {path} failed: {} {}", reply.status, reply.error());
            }
            Err(error) => {
                self.shows = Shows::Failed(error.clone());
                return format!("read {path} failed: {error}");
            }
        };
        let total = reply.total.unwrap_or(reply.body.len() as u64);
        self.size = total;
        self.etag = reply.etag.clone();
        let (shows, text) = read_as(&path, &reply.body, total > reply.body.len() as u64);
        self.shows = shows;
        if let Some(text) = text {
            self.cap(total);
            self.saved = text.clone();
            self.pending = Some(text);
        }
        format!("read {path}: {} bytes of {total}, {}, {} ms{}", reply.body.len(), self.shows.name(), self.read_ms.unwrap_or_default(), if self.read_only { ", read-only" } else { "" })
    }

    /// The answer to a read after a change on disk. `holds(text)` says whether the editor holds
    /// `text`, None when there is no editor.
    pub fn reread_answer(&mut self, answer: Result<Reply, String>, holds: impl Fn(&str) -> Option<bool>) -> Reread {
        let path = self.path.clone();
        let said = |line: String| Reread { line: Some(line), drop_editor: false };
        self.reading = false;
        let reply = match answer {
            Ok(reply) if reply.status == 304 => return Reread { line: None, drop_editor: false },
            Ok(reply) if matches!(reply.status, 200 | 206) => reply,
            // Deleted or moved away: the edits stay, and Save writes the file again.
            Ok(reply) if reply.status == 404 => {
                self.etag = None;
                self.conflict = None;
                self.note = Some(format!("{path} is no longer on disk. Save writes it again."));
                return said(format!("{path} gone from disk"));
            }
            Ok(reply) => {
                self.note = Some(format!("The file on disk could not be read: {} ({})", reply.error(), reply.status));
                return said(format!("reread {path} failed: {} {}", reply.status, reply.error()));
            }
            Err(error) => return said(format!("reread {path} failed: {error}")),
        };
        let total = reply.total.unwrap_or(reply.body.len() as u64);
        let (shows, text) = read_as(&path, &reply.body, total > reply.body.len() as u64);
        let editing = matches!(self.shows, Shows::Text | Shows::Markdown);
        let Some(text) = text else {
            // Unsaved edits are never saved over a version that is not text: its version stays
            // unread, so Save is refused (412) and this note says why.
            if editing && self.dirty {
                self.note = Some(format!("{path} on disk is no longer text. Saving would overwrite it, so it is not saved."));
                return said(format!("{path} changed on disk to non-text under unsaved edits"));
            }
            self.etag = reply.etag.clone();
            self.size = total;
            // A file already in its preview or on the card stays there: its new version shows in place.
            if !matches!(self.shows, Shows::QuickLook | Shows::Card) {
                self.shows = shows;
            }
            self.saved = String::new();
            self.dirty = false;
            return Reread { line: Some(format!("{path} changed on disk: now {}", self.shows.name())), drop_editor: true };
        };
        // A file that was not shown as text (binary, failed, loading) is now: it loads whole.
        if !editing {
            self.etag = reply.etag.clone();
            self.shows = shows;
            self.note = None;
            self.cap(total);
            self.saved = text.clone();
            self.pending = Some(text);
            return said(format!("{path} changed on disk: now {}", self.shows.name()));
        }
        // Our own save coming back, or a write of the same text: nothing to show.
        if text == self.saved {
            self.etag = reply.etag.clone();
            self.cap(total);
            return Reread { line: None, drop_editor: false };
        }
        // The disk holds what the editor holds: a save whose answer a dropped connection lost.
        if self.dirty && holds(&text) == Some(true) {
            self.etag = reply.etag.clone();
            self.cap(total);
            self.saved = text;
            self.dirty = false;
            return said(format!("{path} on disk matches the editor: saved"));
        }
        if self.dirty {
            self.conflict = Some(Theirs { text, etag: reply.etag.clone(), total });
            if let Some(diff) = self.diff.as_mut() {
                *diff = None;
            }
            return said(format!("{path} changed on disk under unsaved edits: conflict"));
        }
        self.etag = reply.etag.clone();
        self.cap(total);
        self.saved = text.clone();
        self.pending = Some(text);
        said(format!("{path} changed on disk: reloaded"))
    }

    /// The write that saves `text`, guarded by the version read; Err with the log line when the
    /// file cannot be saved now. `has_editor` says whether the client made the file's editor.
    pub fn save(&mut self, pane: &str, has_editor: bool, text: &str) -> Result<Put, String> {
        if !has_editor || self.read_only || self.saving || !matches!(self.shows, Shows::Text | Shows::Markdown) {
            return Err(format!("save {} not sent: editor {has_editor}, read-only {}, saving {}, shows {}", self.path, self.read_only, self.saving, self.shows.name()));
        }
        self.saving = true;
        Ok(Put { target: wheel_proto::fetch::pane_target(pane, &self.path), if_match: self.etag.clone(), body: text.as_bytes().to_vec() })
    }

    /// The answer to a save of `text`. Returns the log line and whether to read the file again:
    /// a 412 means the file moved on since it was read, so theirs shows beside ours.
    pub fn saved(&mut self, answer: Result<Reply, String>, text: String, holds: impl Fn(&str) -> Option<bool>, ms: u128) -> (String, bool) {
        let path = self.path.clone();
        self.saving = false;
        match answer {
            Ok(reply) if matches!(reply.status, 200 | 201) => {
                self.etag = reply.etag.clone();
                self.saved = text;
                self.conflict = None;
                self.note = None;
                self.dirty = holds(&self.saved) == Some(false);
                (format!("saved {path}: {} bytes, {} in {ms} ms", self.saved.len(), reply.status), false)
            }
            Ok(reply) if reply.status == 412 => {
                self.etag = None;
                self.saved = String::new();
                (format!("save {path} refused: {} (412)", reply.error()), true)
            }
            Ok(reply) => {
                self.note = Some(format!("Not saved: {} ({})", reply.error(), reply.status));
                (format!("save {path} failed: {} {}", reply.status, reply.error()), false)
            }
            Err(error) => {
                self.note = Some(format!("Not saved: {error}"));
                (format!("save {path} failed: {error}"), false)
            }
        }
    }

    /// The person's answer to a file that changed on disk under unsaved edits: `mine` (the next
    /// save writes over theirs), `theirs`, or `diff`. Returns whether it was one of these.
    pub fn resolve(&mut self, answer: &str) -> bool {
        let Some(theirs) = self.conflict.as_ref() else { return false };
        match answer {
            "mine" => {
                self.etag = theirs.etag.clone();
                self.saved = theirs.text.clone();
                self.conflict = None;
                self.diff = None;
            }
            "theirs" => {
                let theirs = self.conflict.take().expect("checked above");
                self.cap(theirs.total);
                self.etag = theirs.etag;
                self.saved = theirs.text.clone();
                self.pending = Some(theirs.text);
                self.dirty = false;
                self.diff = None;
            }
            "diff" => self.diff = if self.diff.is_some() { None } else { Some(None) },
            _ => return false,
        }
        true
    }

    /// A Markdown file's drawn view or its source. Returns the log line.
    pub fn toggle_source(&mut self) -> Option<String> {
        (self.shows == Shows::Markdown).then(|| {
            self.source = !self.source;
            format!("markdown {}", if self.source { "source" } else { "drawn" })
        })
    }
}

pub fn extension(path: &str) -> String {
    name_of(path).rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// The last part of `path`.
pub fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// A size as Finder writes it: bytes under 1 KB, then KB, MB and GB to one decimal (1000 to a step).
pub fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{:.1} KB", b / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", b / 1e6),
        _ => format!("{:.1} GB", b / 1e9),
    }
}

/// A path in `dir` for a file named `name` that is not there yet: `name`, else `stem 2.ext`, `stem 3.ext`…
pub fn download_target(dir: &str, name: &str) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (1..1000).map(|n| if n == 1 { format!("{dir}/{name}") } else { format!("{dir}/{stem} {n}{ext}") })
        .find(|p| !std::path::Path::new(p).exists())
        .ok_or_else(|| format!("{dir} holds {name} and 999 copies"))
}

/// What a read of `bytes` shows, for a file named `path`: binary when a NUL sits in its first 8 KB.
pub fn classify(path: &str, bytes: &[u8]) -> Shows {
    let extension = extension(path);
    if IMAGES.contains(&extension.as_str()) {
        return Shows::Image;
    }
    if bytes[..bytes.len().min(BINARY_PEEK)].contains(&0) {
        return Shows::Binary;
    }
    if MARKDOWN.contains(&extension.as_str()) { Shows::Markdown } else { Shows::Text }
}

/// What a read of `path` shows, and its text when it is text: a file whose bytes are not UTF-8
/// shows as binary, so a save never rewrites them. `cut` says the read stopped at the cap.
pub fn read_as(path: &str, bytes: &[u8], cut: bool) -> (Shows, Option<String>) {
    match classify(path, bytes) {
        shows @ (Shows::Text | Shows::Markdown) => match decode(bytes, cut) {
            Some(text) => (shows, Some(text)),
            None => (Shows::Binary, None),
        },
        shows => (shows, None),
    }
}

/// `bytes` as text, or None when they are not UTF-8. With `cut`, the read stopped at the cap and
/// may end inside a character, which is dropped.
pub fn decode(bytes: &[u8], cut: bool) -> Option<String> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text.to_owned()),
        Err(e) if cut && e.error_len().is_none() => Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()),
        Err(_) => None,
    }
}

/// The unified diff of `mine` against `theirs`, theirs first.
pub fn diff(theirs: &str, mine: &str) -> String {
    similar::TextDiff::from_lines(theirs, mine).unified_diff().context_radius(3).header("on disk", "yours").to_string()
}

/// Copy the file `asked` names to `target` through `fetch`, `COPY_CHUNK` bytes a read, into a
/// part file of its own renamed into place at the end, so two copies of one file never write
/// the same part. Returns the version read; a version that changes between reads fails the
/// copy, so the copy never mixes two versions. When `target` already holds version `held` and
/// the file is still at it, nothing is read or written. The copy goes into place only while
/// `untouched` says `target` is as it was when the copy began.
pub fn copy_in_ranges(fetch: &dyn Fn(&Ask) -> Result<Reply, String>, asked: Ask, held: Option<&str>, target: &str, untouched: &dyn Fn() -> bool) -> Result<Option<String>, String> {
    use std::io::Write as _;
    static PARTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let part = format!("{target}.{}.part", PARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    if let Some(dir) = std::path::Path::new(target).parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let copied = (|| {
        let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let (mut at, mut version) = (0u64, None);
        loop {
            let unless = if at == 0 { held.filter(|_| std::path::Path::new(target).exists()).map(str::to_owned) } else { None };
            let ask = Ask { range: Some((at, at + COPY_CHUNK - 1)), unless, ..asked.clone() };
            let reply = match fetch(&ask)? {
                // An empty file has no first byte to range over: it is read whole.
                reply if reply.status == 416 && at == 0 => fetch(&Ask { range: None, ..ask })?,
                reply => reply,
            };
            if reply.status == 304 {
                drop(out);
                let _ = std::fs::remove_file(&part);
                return Ok(held.map(str::to_owned));
            }
            if !matches!(reply.status, 200 | 206) {
                return Err(format!("{} ({})", reply.error(), reply.status));
            }
            if at > 0 && reply.etag != version {
                return Err("the file changed while it was copied".into());
            }
            version = reply.etag.clone();
            let whole = reply.total.unwrap_or(reply.body.len() as u64);
            out.write_all(&reply.body).map_err(|e| e.to_string())?;
            at += reply.body.len() as u64;
            if reply.status == 200 || reply.body.is_empty() || at >= whole {
                break;
            }
        }
        drop(out);
        if !untouched() {
            return Err("the copy on this device was saved while the new one was read".into());
        }
        std::fs::rename(&part, target).map_err(|e| e.to_string())?;
        Ok(version)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(body: &str, tag: &str) -> Result<Reply, String> {
        Ok(Reply { status: 200, path: None, mime: None, etag: Some(tag.into()), total: Some(body.len() as u64), body: body.as_bytes().to_vec() })
    }

    fn entry(name: &str, kind: FsKind) -> FsEntry {
        serde_json::from_value(serde_json::json!({"name": name, "kind": match kind { FsKind::Dir => "dir", FsKind::File => "file", FsKind::Other => "other" }, "size": 3})).unwrap()
    }

    #[test]
    fn a_nul_in_the_first_8_kb_makes_a_file_binary_and_extensions_pick_the_rest() {
        assert_eq!(classify("a.rs", b"fn main() {}"), Shows::Text);
        assert_eq!(classify("notes.MD", b"# hi"), Shows::Markdown);
        assert_eq!(classify("x.png", b"\x89PNG\0"), Shows::Image);
        assert_eq!(classify("blob", b"ab\0cd"), Shows::Binary);
        let mut late = vec![b'a'; BINARY_PEEK];
        late.push(0);
        assert_eq!(classify("late.txt", &late), Shows::Text);
    }

    #[test]
    fn text_must_be_utf8_except_a_character_the_cap_cut_in_two() {
        assert_eq!(decode("héllo".as_bytes(), false).as_deref(), Some("héllo"));
        assert_eq!(decode(b"caf\xe9", false), None);
        let cut = &"aé".as_bytes()[..2];
        assert_eq!(decode(cut, true).as_deref(), Some("a"));
        assert_eq!(decode(cut, false), None);
    }

    #[test]
    fn only_utf8_text_is_text() {
        assert_eq!(read_as("a.txt", b"caf\xe9", false), (Shows::Binary, None));
        assert_eq!(read_as("a.txt", b"cafe", false), (Shows::Text, Some("cafe".into())));
        assert_eq!(read_as("a.md", b"# x", false).0, Shows::Markdown);
        assert_eq!(read_as("a.png", b"\x89PNG", false), (Shows::Image, None));
    }

    #[test]
    fn a_file_past_the_cap_is_read_only_and_one_back_under_it_is_editable() {
        let mut open = Doc::new("a.log", 0);
        open.cap(TEXT_MOST + 1);
        assert!(open.read_only && open.note.as_deref().is_some_and(|n| n.starts_with("Read-only")));
        open.cap(TEXT_MOST);
        assert!(!open.read_only && open.note.is_none());
        open.note = Some("Not saved: refused (500)".into());
        open.cap(10);
        assert_eq!(open.note.as_deref(), Some("Not saved: refused (500)"), "a note that is not the cap's stays");
    }

    #[test]
    fn a_change_under_unsaved_edits_is_a_conflict_and_the_editors_own_text_is_a_save() {
        let mut doc = Doc::new("a.rs", 0);
        doc.read(reply("one\n", "\"v1\""));
        assert_eq!((doc.shows.clone(), doc.pending.take().as_deref()), (Shows::Text, Some("one\n")));
        doc.dirty = true;
        let r = doc.reread_answer(reply("mine\n", "\"v2\""), |t| Some(t == "mine\n"));
        assert!(r.line.is_some_and(|l| l.contains("matches the editor")) && !doc.dirty && doc.etag.as_deref() == Some("\"v2\""));
        doc.dirty = true;
        doc.reread_answer(reply("theirs\n", "\"v3\""), |_| Some(false));
        assert!(doc.conflict.is_some() && doc.dirty);
        assert!(doc.resolve("theirs") && !doc.dirty && doc.pending.as_deref() == Some("theirs\n"));
        assert!(doc.hold_for("b.rs").is_none(), "a clean file is never held");
    }

    #[test]
    fn a_refused_save_reads_again_and_a_save_while_reading_waits() {
        let mut doc = Doc::new("a.rs", 0);
        doc.read(reply("x", "\"v1\""));
        let put = doc.save("p1", true, "y").unwrap();
        assert_eq!(put.if_match.as_deref(), Some("\"v1\""));
        assert!(doc.save("p1", true, "z").is_err(), "one save at a time");
        let refused = Ok(Reply { status: 412, path: None, mime: None, etag: None, total: None, body: vec![] });
        assert!(doc.saved(refused, "y".into(), |_| Some(true), 1).1);
        assert!(doc.reread("p1").is_some() && doc.reread("p1").is_none() && doc.asked_again);
    }

    #[test]
    fn the_tree_lists_open_folders_under_them_folders_first() {
        let mut folder = Folder::new("/r".into(), true, None);
        folder.listed("", &[entry("b.txt", FsKind::File), entry(".git", FsKind::Dir), entry("src", FsKind::Dir)], None);
        assert_eq!(folder.toggle("src"), (true, true));
        let names: Vec<(String, usize)> = folder.rows().into_iter().map(|r| (r.name, r.depth)).collect();
        assert_eq!(names, [("src".into(), 0), ("Loading…".into(), 1), (".git".into(), 0), ("b.txt".into(), 0)]);
        folder.listed("src", &[entry("main.rs", FsKind::File)], None);
        assert_eq!(folder.rows()[1].path, "src/main.rs");
        assert_eq!(folder.size_of("src/main.rs"), 3);
        assert_eq!(folder.touched(&["src/main.rs".into()]), BTreeSet::from(["src".to_owned()]));
    }

    #[test]
    fn sizes_read_as_finder_writes_them_and_downloads_never_overwrite() {
        assert_eq!(size_text(999), "999 bytes");
        assert_eq!(size_text(1_500), "1.5 KB");
        assert_eq!(size_text(12_300_000), "12.3 MB");
        let dir = std::env::temp_dir().join(format!("wheel-download-test-{}", std::process::id()));
        let dir = dir.to_string_lossy().into_owned();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(download_target(&dir, "a.pdf").unwrap(), format!("{dir}/a.pdf"));
        std::fs::write(format!("{dir}/a.pdf"), "x").unwrap();
        assert_eq!(download_target(&dir, "a.pdf").unwrap(), format!("{dir}/a 2.pdf"));
        assert_eq!(download_target(&dir, "blob").unwrap(), format!("{dir}/blob"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_remote_copy_reads_in_ranges_and_refuses_a_file_that_changes_under_it() {
        let dir = std::env::temp_dir().join(format!("wheel-copy-test-{}", std::process::id()));
        let target = dir.join("a/b.bin").to_string_lossy().into_owned();
        let data: Vec<u8> = (0..(COPY_CHUNK * 2 + 10)).map(|i| (i % 251) as u8).collect();
        let reads = std::cell::Cell::new(0);
        let serve = |tag: &'static str| {
            let (data, reads) = (&data, &reads);
            move |ask: &Ask| {
                reads.set(reads.get() + 1);
                let (a, b) = ask.range.unwrap();
                let end = (b + 1).min(data.len() as u64);
                let tag = if tag == "moves" && a > 0 { "\"v2\"" } else { "\"v1\"" };
                Ok(Reply { status: 206, path: None, mime: None, etag: Some(tag.into()), total: Some(data.len() as u64), body: data[a as usize..end as usize].to_vec() })
            }
        };
        let ask = Ask { path: "b.bin".into(), pane: Some("p1".into()), ..Default::default() };
        assert_eq!(copy_in_ranges(&serve("still"), ask.clone(), None, &target, &|| true), Ok(Some("\"v1\"".into())));
        assert_eq!(reads.get(), 3, "three reads of at most 8 MB");
        assert_eq!(std::fs::read(&target).unwrap(), data);
        // A copy still at the host's version is not read again.
        let unchanged = |ask: &Ask| {
            reads.set(reads.get() + 1);
            assert_eq!(ask.unless.as_deref(), Some("\"v1\""));
            Ok(Reply { status: 304, path: None, mime: None, etag: Some("\"v1\"".into()), total: None, body: vec![] })
        };
        assert_eq!(copy_in_ranges(&unchanged, ask.clone(), Some("\"v1\""), &target, &|| true), Ok(Some("\"v1\"".into())));
        assert_eq!((reads.get(), std::fs::read(&target).unwrap() == data), (4, true));
        // A save to the copy while the new one is read keeps the save.
        std::fs::write(&target, "saved meanwhile").unwrap();
        assert!(copy_in_ranges(&serve("still"), ask.clone(), None, &target, &|| false).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "saved meanwhile");
        assert!(copy_in_ranges(&serve("moves"), ask, None, &target, &|| true).is_err());
        let parts: Vec<_> = std::fs::read_dir(dir.join("a")).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".part")).collect();
        assert!(parts.is_empty(), "a failed copy leaves no part file: {parts:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_diff_shows_theirs_against_yours() {
        let text = diff("one\ntwo\n", "one\nTWO\n");
        assert!(text.contains("-two") && text.contains("+TWO"), "{text}");
    }
}
