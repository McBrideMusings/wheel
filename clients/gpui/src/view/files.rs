//! The Files pane (ADR-0068): a tree of one folder on the pane's wheeld beside a viewer, or one
//! file with no tree. wheeld lists, watches, reads and writes the files (`fs_list`, `fs_watch`,
//! `GET` and `PUT /file?pane=…`); this client holds the text it read in an editor and saves the
//! whole text back with the version it read, so a save never overwrites a write it has not seen.
use super::*;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::list::ListItem;
use gpui_component::tree::{tree, TreeItem, TreeState};
use gpui::{img, Focusable as _, ImageSource};
use std::collections::BTreeSet;
use std::time::Instant;
use std::cell::Cell;
use wheel_gpui_core::native::Embedded;
use wheel_proto::{FsEntry, FsKind};

/// A text file larger than this opens read-only, showing this much of it.
pub(super) const TEXT_MOST: u64 = 10 * 1024 * 1024;
/// A NUL byte in this much of the start of a file makes it binary.
const BINARY_PEEK: usize = 8 * 1024;
/// What the chat draws as a picture.
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
const MARKDOWN: &[&str] = &["md", "markdown", "mdx"];
/// The tree column's width, at most, and its share of a narrow pane.
const TREE_MOST: f32 = 240.;
const TREE_SHARE: f32 = 0.35;
const TREE_LEAST: f32 = 120.;
/// Never let the tree squeeze the viewer below this.
const VIEWER_LEAST: f32 = 160.;
const DIVIDER_GRAB: f32 = 8.;
/// The viewer's top line: the file's name, Save and the Markdown toggle.
const BAR_H: f32 = 26.;

/// Every Files pane this window shows, and the requests waiting on wheeld.
#[derive(Default)]
pub struct FilesState {
    panes: HashMap<String, FilesPane>,
    /// Counts reconnects: a watch lives on one connection, and an answer from a dropped one is ignored.
    connection: u64,
    /// The panes with unsaved edits last reported to wheeld (`panes_dirty`), and on which connection.
    dirty_sent: Option<(u64, Vec<String>)>,
    /// `fs_list` requests by id: the pane and the folder asked for.
    lists: HashMap<u64, (String, String)>,
    /// Where this frame placed each Files pane's body: rect, hidden, holes, alpha (`sync_native`).
    pub(super) places: HashMap<String, Placement>,
    /// The Quick Look slots open, by slot key, with what each shows and where it was placed.
    looks: HashMap<String, (Embedded, Option<Placement>)>,
    /// Remote files copied to this Mac to open in another app, and their saves back.
    pub(super) opened: super::open_file::Opened,
    /// A close's Save: the panes still saving, and the step to run once each has saved.
    then: Option<(Vec<String>, super::commands::Pending)>,
    /// The path bar being edited: the pane and the draft.
    pub(super) path_edit: Option<(String, String)>,
    /// `fs_set_root` requests by id: the pane asked.
    roots: HashMap<u64, String>,
    /// The divider being dragged: the pane, the pointer's x at the press and the tree's width then.
    pub(super) tree_drag: Option<(String, f32, f32)>,
}

impl FilesState {
    /// Whether this window keeps a Files pane `pane`.
    pub fn has(&self, pane: &str) -> bool {
        self.panes.contains_key(pane)
    }
    /// A dropped connection never answers its reads and saves: they are asked again on the new one.
    pub fn reconnected(&mut self) {
        self.connection += 1;
        self.lists.clear();
        self.roots.clear();
        // A close waiting on a save the old connection carried is dropped, so a later save never runs it.
        self.then = None;
        for pane in self.panes.values_mut() {
            pane.watched = None;
            if let Some(open) = pane.open.as_mut().filter(|o| o.reading || o.saving) {
                open.reading = false;
                open.saving = false;
                open.asked_again = true;
            }
        }
    }
}

pub struct FilesPane {
    root: String,
    /// The pane may change its folder: it shows the path bar.
    free: bool,
    /// A one-file pane's file, relative to `root`.
    file: Option<String>,
    /// The connection `fs_watch` and the first listing were sent on.
    watched: Option<u64>,
    /// Each listed folder's entries, by its path relative to `root` (`""` for `root`).
    listings: HashMap<String, Vec<FsEntry>>,
    /// Why a folder could not be listed.
    errors: HashMap<String, String>,
    /// Why wheeld refused the folder the path bar asked for.
    path_error: Option<String>,
    expanded: BTreeSet<String>,
    tree: Option<gpui::Entity<TreeState>>,
    /// The tree's items need building again from `listings` and `expanded`.
    tree_stale: bool,
    open: Option<OpenFile>,
    /// The tree's width once dragged; none means the default share.
    tree_w: Option<f32>,
    /// The tree is collapsed: the viewer takes the whole pane.
    tree_hidden: bool,
}

/// What the viewer shows of the open file.
#[derive(Clone, Debug, PartialEq)]
enum Shows {
    Loading,
    Text,
    Markdown,
    Image,
    /// Read as bytes that are not text: Quick Look or the card is picked on the next frame.
    Binary,
    QuickLook,
    /// The name, size, type and date card, for a file Quick Look cannot show.
    Card,
    Failed(String),
}

impl Shows {
    fn name(&self) -> &'static str {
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
struct Theirs {
    text: String,
    etag: Option<String>,
    /// The file's whole length, which `text` stops short of past the cap.
    total: u64,
}

struct OpenFile {
    /// Relative to the pane's folder.
    path: String,
    size: u64,
    shows: Shows,
    language: String,
    editor: Option<gpui::Entity<InputState>>,
    /// Text for the editor, set on the next frame (an input changes only with the window).
    pending: Option<String>,
    /// The text last read or saved, and its version.
    saved: String,
    etag: Option<String>,
    dirty: bool,
    read_only: bool,
    /// A line over the viewer: a cut-short file, a failed save.
    note: Option<String>,
    conflict: Option<Theirs>,
    /// The diff of the editor's text against theirs, shown in place of the editor; its text is
    /// None until made, and again after either side changes.
    diff: Option<(Option<String>, Option<gpui::Entity<InputState>>)>,
    /// The Markdown last drawn and its blocks, parsed again only when the text changes.
    drawn_md: RefCell<Option<(String, Rc<Vec<Block>>)>>,
    /// A Markdown file shows its source in the editor instead of drawn.
    source: bool,
    saving: bool,
    /// A file asked for while this one had unsaved edits, opened when they are discarded.
    asked: Option<String>,
    /// A read or a save is on its way, so a change event asks again after it.
    reading: bool,
    asked_again: bool,
    /// When the open was asked, and how long the read and the first frame with the text took.
    started: Instant,
    /// What the editor held at the last frame, and whether it had the keyboard, for `/state`.
    seen: Option<(usize, String, bool)>,
    read_ms: Option<u128>,
    shown_ms: Option<u128>,
    /// The file's type as this Mac names it, for a file shown in Quick Look or on the card.
    type_name: Option<String>,
    /// The file on this Mac (a remote file's cached copy), and the version it holds.
    local: Option<(String, Option<String>)>,
    /// A copy is on its way.
    copying: bool,
    /// The version whose copy failed: it is not asked again until the file changes.
    copy_failed: Option<Option<String>>,
    /// Where the viewer's body was drawn (window points from the top left), for the Quick Look view.
    body: Rc<Cell<Option<[f32; 4]>>>,
    /// Where the last Download wrote the file, or why it could not.
    downloaded: Option<Result<String, String>>,
}

/// What to do once a file is on this Mac.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    Preview,
    Download,
}

impl OpenFile {
    fn new(path: &str, size: u64) -> Self {
        let extension = extension(path);
        OpenFile {
            path: path.to_owned(),
            size,
            shows: Shows::Loading,
            language: if extension.is_empty() { "text".into() } else { extension },
            editor: None,
            pending: None,
            saved: String::new(),
            etag: None,
            dirty: false,
            read_only: false,
            note: None,
            conflict: None,
            diff: None,
            drawn_md: RefCell::default(),
            source: false,
            saving: false,
            asked: None,
            reading: true,
            asked_again: false,
            started: Instant::now(),
            seen: None,
            read_ms: None,
            shown_ms: None,
            type_name: None,
            local: None,
            copying: false,
            copy_failed: None,
            body: Rc::default(),
            downloaded: None,
        }
    }
    /// Hold `total`, the file's length: a file longer than the cap was read only in part, so it is
    /// read-only and a save never cuts it to what was read.
    fn cap(&mut self, total: u64) {
        let was = std::mem::replace(&mut self.read_only, total > TEXT_MOST);
        self.size = total;
        if self.read_only {
            self.note = Some(format!("Read-only: showing the first {} MB of {:.1} MB", TEXT_MOST / (1024 * 1024), total as f64 / (1024. * 1024.)));
        } else if was {
            self.note = None;
        }
    }
    /// Whether the editor is what the viewer shows now.
    fn editing(&self) -> bool {
        self.diff.is_none() && (self.shows == Shows::Text || (self.shows == Shows::Markdown && self.source))
    }
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// What one read of a remote copy asks for at most, so a large file never sits whole in memory.
const COPY_CHUNK: u64 = 8 * 1024 * 1024;

/// Copy the file `asked` names to `target` through `fetch`, `COPY_CHUNK` bytes a read, into a
/// part file of its own renamed into place at the end, so two copies of one file never write
/// the same part. Returns the version read; a version that changes between reads fails the
/// copy, so the copy never mixes two versions. When `target` already holds version `held` and
/// the file is still at it, nothing is read or written. The copy goes into place only while
/// `untouched` says `target` is as it was when the copy began.
pub(super) fn copy_in_ranges(fetch: &dyn Fn(&wheel_proto::fetch::Ask) -> Result<wheel_proto::fetch::Reply, String>, asked: wheel_proto::fetch::Ask, held: Option<&str>, target: &str, untouched: &dyn Fn() -> bool) -> Result<Option<String>, String> {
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
            let ask = wheel_proto::fetch::Ask { range: Some((at, at + COPY_CHUNK - 1)), unless, ..asked.clone() };
            let reply = match fetch(&ask)? {
                // An empty file has no first byte to range over: it is read whole.
                reply if reply.status == 416 && at == 0 => fetch(&wheel_proto::fetch::Ask { range: None, ..ask })?,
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
            return Err("the copy on this Mac was saved while the new one was read".into());
        }
        std::fs::rename(&part, target).map_err(|e| e.to_string())?;
        Ok(version)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied
}

/// A size as Finder writes it: bytes under 1 KB, then KB, MB and GB to one decimal (1000 to a step).
fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{:.1} KB", b / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", b / 1e6),
        _ => format!("{:.1} GB", b / 1e9),
    }
}

/// A path in `dir` for a file named `name` that is not there yet: `name`, else `stem 2.ext`, `stem 3.ext`…
fn download_target(dir: &str, name: &str) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (1..1000).map(|n| if n == 1 { format!("{dir}/{name}") } else { format!("{dir}/{stem} {n}{ext}") })
        .find(|p| !std::path::Path::new(p).exists())
        .ok_or_else(|| format!("{dir} holds {name} and 999 copies"))
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// What a read of `bytes` shows, for a file named `path`: binary when a NUL sits in its first 8 KB.
fn classify(path: &str, bytes: &[u8]) -> Shows {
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
fn read_as(path: &str, bytes: &[u8], cut: bool) -> (Shows, Option<String>) {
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
fn decode(bytes: &[u8], cut: bool) -> Option<String> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text.to_owned()),
        Err(e) if cut && e.error_len().is_none() => Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()),
        Err(_) => None,
    }
}

/// The editor's syntax colours: the base16-ocean dark palette the chat's code blocks draw with
/// (`markdown::highlight`), so a file and the same code in a reply match.
pub fn highlight_theme() -> gpui_component::highlighter::HighlightTheme {
    let (red, orange, yellow, green, cyan, blue, purple, brown, comment, fg) =
        ("#bf616a", "#d08770", "#ebcb8b", "#a3be8c", "#96b5b4", "#8fa1b3", "#b48ead", "#ab7967", "#65737e", "#c0c5ce");
    let c = |color: &str| serde_json::json!({"color": color});
    let style = serde_json::json!({
        "editor.foreground": fg,
        "editor.background": format!("#{:06x}", crate::racks::PANE_BG),
        "editor.active_line.background": format!("#{:06x}", crate::racks::SURFACE_RAISED),
        "editor.line_number": comment,
        "editor.active_line_number": fg,
        "syntax": {
            "attribute": c(yellow), "boolean": c(orange), "comment": c(comment), "comment.doc": c(comment), "constant": c(orange),
            "constructor": c(yellow), "embedded": c(brown), "function": c(blue), "keyword": c(purple), "label": c(red),
            "link_text": c(blue), "link_uri": c(cyan), "number": c(orange), "operator": c(fg), "property": c(red),
            "punctuation": c(fg), "punctuation.bracket": c(fg), "punctuation.delimiter": c(fg), "punctuation.special": c(cyan),
            "string": c(green), "string.escape": c(cyan), "string.regex": c(cyan), "string.special": c(cyan), "string.special.symbol": c(cyan),
            "tag": c(red), "text.literal": c(green), "title": c(blue), "type": c(yellow), "variable": c(fg), "variable.special": c(red),
            "emphasis": c(fg), "emphasis.strong": c(fg),
        },
    });
    gpui_component::highlighter::HighlightTheme {
        name: "base16-ocean.dark".into(),
        appearance: gpui_component::ThemeMode::Dark,
        style: serde_json::from_value(style).expect("the Files pane's highlight theme parses"),
    }
}

/// The unified diff of `mine` against `theirs`, theirs first.
fn diff(theirs: &str, mine: &str) -> String {
    similar::TextDiff::from_lines(theirs, mine).unified_diff().context_radius(3).header("on disk", "yours").to_string()
}

/// Whether the editor takes `k` rather than the window: every key but the app's own ⌘ chords.
fn editor_takes(k: &gpui::Keystroke) -> bool {
    if !k.modifiers.platform {
        return true;
    }
    matches!(k.key.as_str(), "a" | "c" | "v" | "x" | "z" | "f" | "g" | "left" | "right" | "up" | "down" | "backspace" | "delete" | "[" | "]" | "/")
}

impl Client {
    /// Keep a state for every Files pane the spaces hold, the tray's included so a pane put away
    /// keeps its unsaved edits; on a new connection list each one's folder and watch it.
    pub(super) fn tick_files(&mut self, cx: &mut Context<Self>) {
        let shown: Vec<(String, String, Option<String>, bool)> = self.spaces.iter().flat_map(|s| s.all())
            .filter(|l| l.kind == "files")
            .filter_map(|l| l.files.clone().map(|(root, file, free)| (l.id.clone(), root, file, free)))
            .collect();
        self.files.panes.retain(|id, _| shown.iter().any(|(s, _, _, _)| s == id));
        if self.files.path_edit.as_ref().is_some_and(|(pane, _)| !self.files.panes.contains_key(pane)) {
            self.files.path_edit = None;
        }
        let connection = self.files.connection;
        let up = self.link == Link::Up && self.server_has("fs_watch");
        // wheeld holds no editor text, so it learns which panes `wheel pane close` must refuse.
        if self.link == Link::Up && self.server_has("panes_dirty") {
            let mut dirty: Vec<String> = self.files.panes.iter().filter(|(_, p)| p.open.as_ref().is_some_and(|o| o.dirty)).map(|(id, _)| id.clone()).collect();
            dirty.sort();
            if self.files.dirty_sent.as_ref() != Some(&(connection, dirty.clone())) {
                let req = self.req();
                self.send(&ClientMsg::PanesDirty { req: Some(req), panes: dirty.clone() });
                self.files.dirty_sent = Some((connection, dirty));
            }
        }
        for (id, root, file, free) in shown {
            let file = file.map(|f| f.strip_prefix(&format!("{root}/")).map(str::to_owned).unwrap_or(f));
            let same = self.files.panes.get(&id).is_some_and(|p| p.root == root && p.file == file && p.free == free);
            if !same {
                self.log(format!("files {id}: shows {root}{}", file.as_deref().map(|f| format!(" file {f}")).unwrap_or_default()));
                self.files.panes.insert(id.clone(), FilesPane { root, free, file: file.clone(), watched: None, listings: HashMap::new(), errors: HashMap::new(), path_error: None, expanded: BTreeSet::new(), tree: None, tree_stale: true, open: None, tree_w: None, tree_hidden: false });
            }
            if !up || self.files.panes.get(&id).is_some_and(|p| p.watched == Some(connection)) {
                continue;
            }
            self.files.panes.get_mut(&id).expect("inserted above").watched = Some(connection);
            let req = self.req();
            self.send(&ClientMsg::FsWatch { req: Some(req), pane: id.clone() });
            match &file {
                None => {
                    let listed: Vec<String> = self.files.panes.get(&id).map(|p| p.listings.keys().cloned().chain([String::new()]).collect()).unwrap_or_default();
                    for dir in listed.into_iter().collect::<BTreeSet<_>>() {
                        self.files_list(&id, &dir);
                    }
                    // An open file may have changed while the connection was down.
                    if self.files.panes.get(&id).is_some_and(|p| p.open.is_some()) {
                        self.files_reread(&id, cx);
                    }
                }
                // A one-file pane opens its file; on a new connection, reads it again.
                Some(file) => match self.files.panes.get(&id).and_then(|p| p.open.as_ref()) {
                    None => self.files_open(&id, file, cx),
                    Some(_) => self.files_reread(&id, cx),
                },
            }
        }
        let due: Vec<String> = self.files.panes.iter().filter(|(_, p)| p.open.as_ref().is_some_and(|o| o.asked_again && !o.reading && !o.saving)).map(|(id, _)| id.clone()).collect();
        for pane in due {
            self.files_after_read(&pane, cx);
        }
        self.files_pick_binary(cx);
    }

    /// A file read as bytes that are not text goes to Quick Look when this Mac's type for it is
    /// one Quick Look draws, else to the card; a Quick Look file is put on this Mac to show.
    fn files_pick_binary(&mut self, cx: &mut Context<Self>) {
        let mut copy = vec![];
        let mut list = vec![];
        for (id, p) in self.files.panes.iter_mut() {
            let Some(open) = p.open.as_mut() else { continue };
            if open.shows == Shows::Binary {
                let kind = crate::appkit::quick_look::file_type(&extension(&open.path));
                open.shows = if kind.as_ref().is_some_and(|k| k.previews) { Shows::QuickLook } else { Shows::Card };
                open.type_name = kind.map(|k| k.name);
                let dir = parent(&open.path).to_owned();
                if open.shows == Shows::Card && !p.listings.contains_key(&dir) {
                    list.push((id.clone(), dir));
                }
            }
            let failed = open.copy_failed.as_ref() == Some(&open.etag);
            if open.shows == Shows::QuickLook && !open.copying && !failed && open.local.as_ref().is_none_or(|(_, version)| *version != open.etag) {
                copy.push(id.clone());
            }
        }
        // The card's date is the listing's.
        for (pane, dir) in list {
            self.files_list(&pane, &dir);
        }
        for pane in copy {
            self.files_copy(&pane, Then::Preview, cx);
        }
    }

    /// Put the open file on this Mac, then `then`: a file on this Mac's wheeld is already there;
    /// one on another machine's is copied by [`Client::copy_to_mac`], the copy Open opens too.
    fn files_copy(&mut self, pane: &str, then: Then, cx: &mut Context<Self>) {
        let remote = self.daemon_is_remote();
        let Some(p) = self.files.panes.get_mut(pane) else { return };
        let root = p.root.clone();
        let Some(open) = p.open.as_mut() else { return };
        let (path, etag) = (open.path.clone(), open.etag.clone());
        if !remote {
            open.local = Some((join(&root, &path), etag));
            self.files_copied(pane, then);
            return;
        }
        if open.local.as_ref().is_some_and(|(_, version)| *version == etag) {
            self.files_copied(pane, then);
            return;
        }
        open.copying = true;
        let (connection, key) = (self.files.connection, pane.to_owned());
        let held = super::open_file::FileAt::Pane { pane: pane.to_owned(), root, path: path.clone() };
        self.copy_to_mac(held, move |this, answer, _| {
            if this.files.connection != connection {
                return;
            }
            let Some(open) = this.files.panes.get_mut(&key).and_then(|p| p.open.as_mut()).filter(|o| o.path == path) else { return };
            open.copying = false;
            open.copy_failed = answer.as_ref().err().map(|_| open.etag.clone());
            match answer {
                // The Mac's copy holds a save its host has not taken: it is not the host's file, so
                // neither Quick Look nor Download takes it for that.
                Ok((target, false)) => {
                    open.copy_failed = Some(open.etag.clone());
                    open.note = Some(format!("This Mac's copy of {path}, at {target}, holds edits its host has not taken."));
                    this.log(format!("files {key}: copy {path} kept: unsent edits at {target}"));
                }
                Ok((target, true)) => {
                    let version = open.etag.clone();
                    open.local = Some((target.clone(), version));
                    this.log(format!("files {key}: copied {path} to {target}"));
                    this.files_copied(&key, then);
                }
                Err(error) => {
                    open.note = Some(format!("Could not copy {path} to this Mac: {error}"));
                    this.log(format!("files {key}: copy {path} failed: {error}"));
                }
            }
        }, cx);
    }

    /// The Mac's copy of `absolute` (on this window's wheeld) holds the host's version again: each
    /// Files pane showing it forgets the copy it refused, and copies it anew when it needs one.
    pub(super) fn files_copy_replaced(&mut self, absolute: &str) {
        for p in self.files.panes.values_mut() {
            let root = p.root.clone();
            if let Some(open) = p.open.as_mut().filter(|o| format!("{}/{}", root.trim_end_matches('/'), o.path) == absolute && o.copy_failed.is_some()) {
                open.copy_failed = None;
                open.local = None;
                open.note = None;
            }
        }
    }

    /// Open the pane's open file in its app, through the one open-file route.
    fn files_open_in_app(&mut self, pane: &str, cx: &mut Context<Self>) {
        let Some(p) = self.files.panes.get(pane) else { return };
        let Some(open) = p.open.as_ref() else { return };
        let held = super::open_file::FileAt::Pane { pane: pane.to_owned(), root: p.root.clone(), path: open.path.clone() };
        let mut record = serde_json::json!({});
        self.open_wheeld_file(held, super::open_file::How::Default, &mut record, cx);
        self.log(format!("files {pane}: open: {record}"));
    }

    /// The open file is on this Mac: copy it to Downloads.
    fn files_copied(&mut self, pane: &str, then: Then) {
        let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()) else { return };
        let Some((local, _)) = open.local.clone() else { return };
        match then {
            Then::Preview => {}
            Then::Download => {
                let name = local.rsplit('/').next().unwrap_or(&local).to_owned();
                let home = std::env::var("HOME").unwrap_or_default();
                let result = download_target(&format!("{home}/Downloads"), &name)
                    .and_then(|target| std::fs::copy(&local, &target).map(|_| target).map_err(|e| e.to_string()));
                let line = format!("files {pane}: download {local}: {result:?}");
                open.downloaded = Some(result);
                self.log(line);
            }
        }
    }

    /// Open, place and close each Files pane's Quick Look view: on the viewer's body while its
    /// file shows in Quick Look and is on this Mac, hidden while the pane is not drawn.
    pub(super) fn sync_files_native(&mut self) {
        let mut wanted: HashMap<String, (Embedded, Placement)> = HashMap::new();
        for (id, p) in &self.files.panes {
            let Some(open) = p.open.as_ref().filter(|o| o.shows == Shows::QuickLook && o.diff.is_none()) else { continue };
            let Some((local, _)) = open.local.as_ref() else { continue };
            let place = match (self.files.places.get(id), open.body.get()) {
                (Some((_, hidden, holes, alpha)), Some(b)) => ([f64::from(b[0]), f64::from(b[1]), f64::from(b[2]), f64::from(b[3])], *hidden, holes.clone(), *alpha),
                _ => ([0.; 4], true, vec![], 1.),
            };
            wanted.insert(format!("{id}#quicklook"), (Embedded::QuickLook { path: local.clone(), version: open.local.as_ref().and_then(|l| l.1.clone()) }, place));
        }
        let gone: Vec<String> = self.files.looks.keys().filter(|k| !wanted.contains_key(*k)).cloned().collect();
        for key in gone {
            self.native.close_embed(&key);
            self.files.looks.remove(&key);
        }
        for (key, (what, place)) in wanted {
            let slot = self.files.looks.entry(key.clone()).or_insert_with(|| (what.clone(), None));
            if slot.1.is_none() || slot.0 != what {
                self.native.open_embed(&key, &what);
                slot.0 = what;
            }
            if slot.1.as_ref() != Some(&place) {
                self.native.place(&key, place.0, place.1, &place.2, place.3);
                slot.1 = Some(place);
            }
        }
    }

    fn files_list(&mut self, pane: &str, dir: &str) {
        let req = self.req();
        self.files.lists.insert(req, (pane.to_owned(), dir.to_owned()));
        self.send(&ClientMsg::FsList { req: Some(req), pane: pane.to_owned(), path: dir.to_owned() });
    }

    /// wheeld's `fs_list` and `fs_changed`. Returns whether the message was one of these.
    pub(super) fn on_files_message(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::FsList { req, pane, path, entries, error } => {
                if self.files.lists.remove(req).is_none() {
                    return false;
                }
                let Some(p) = self.files.panes.get_mut(pane) else { return true };
                match error {
                    Some(error) => {
                        p.errors.insert(path.clone(), error.clone());
                        p.listings.remove(path);
                    }
                    None => {
                        p.errors.remove(path);
                        p.listings.insert(path.clone(), entries.clone());
                    }
                }
                p.tree_stale = true;
                self.log(format!("files {pane}: listed {:?}: {} entries{}", path, entries.len(), error.as_deref().map(|e| format!(", {e}")).unwrap_or_default()));
                true
            }
            ServerMsg::FsChanged { pane, paths } => {
                let Some(p) = self.files.panes.get_mut(pane) else { return true };
                let mut relist: BTreeSet<String> = BTreeSet::new();
                for path in paths {
                    for dir in [parent(path), path.as_str()] {
                        if p.listings.contains_key(dir) {
                            relist.insert(dir.to_owned());
                        }
                    }
                }
                // The open file is read again on the next frame (`tick_files`), or after a read or save on its way.
                if let Some(open) = p.open.as_mut().filter(|o| paths.iter().any(|c| c == &o.path || c.is_empty())) {
                    open.asked_again = true;
                }
                self.log(format!("files {pane}: changed {paths:?}"));
                for dir in relist {
                    self.files_list(pane, &dir);
                }
                true
            }
            ServerMsg::Ok { req } => {
                let Some(pane) = self.files.roots.remove(req) else { return false };
                self.files.path_edit = None;
                if let Some(p) = self.files.panes.get_mut(&pane) {
                    p.path_error = None;
                }
                self.log(format!("files {pane}: root changed"));
                true
            }
            ServerMsg::Error { req: Some(req), message, .. } => {
                let Some(pane) = self.files.roots.remove(req) else { return false };
                self.log(format!("files {pane}: root refused: {message}"));
                if let Some(p) = self.files.panes.get_mut(&pane) {
                    p.path_error = Some(message.clone());
                }
                true
            }
            _ => false,
        }
    }

    /// Ask wheeld to show `path` as the pane's folder: absolute, `~`, or read against the folder
    /// shown now (`..` is up one). The pane changes when wheeld answers `ok` and the layout follows.
    fn files_set_root(&mut self, pane: &str, path: &str) {
        if !self.server_has("fs_set_root") {
            if let Some(p) = self.files.panes.get_mut(pane) {
                p.path_error = Some("This server cannot change a Files pane's folder; restart it to update.".into());
            }
            return;
        }
        let req = self.req();
        self.files.roots.insert(req, pane.to_owned());
        self.log(format!("files {pane}: set root {path:?}"));
        self.send(&ClientMsg::FsSetRoot { req: Some(req), pane: pane.to_owned(), path: path.to_owned() });
    }

    /// The path bar's Up button: the folder above the pane's.
    fn files_up(&mut self, pane: &str, _cx: &mut Context<Self>) {
        self.files_set_root(pane, "..");
    }

    /// A press on the path: its text becomes a field holding the folder, ready to type over.
    fn files_path_start(&mut self, pane: &str, _cx: &mut Context<Self>) {
        let Some(p) = self.files.panes.get_mut(pane) else { return };
        p.path_error = None;
        self.files.path_edit = Some((pane.to_owned(), p.root.clone()));
        self.native.focus("");
    }

    /// A key typed while `pane`'s path field is being edited: Return asks for the folder typed,
    /// Escape puts the field away. Returns false when `pane` has no field open.
    pub(super) fn files_path_key(&mut self, pane: &str, key: &str) -> bool {
        let Some((editing, draft)) = self.files.path_edit.as_mut().filter(|(p, _)| p == pane) else { return false };
        let editing = editing.clone();
        match key {
            "escape" => {
                self.files.path_edit = None;
                if let Some(p) = self.files.panes.get_mut(&editing) {
                    p.path_error = None;
                }
            }
            "enter" => {
                let typed = draft.trim().to_owned();
                if typed.is_empty() {
                    self.files.path_edit = None;
                } else {
                    self.files_set_root(&editing, &typed);
                }
            }
            _ => {}
        }
        true
    }

    /// A press on a tree row: a folder opens or closes, a file opens in the viewer.
    pub(super) fn files_click(&mut self, pane: &str, path: &str, folder: bool, cx: &mut Context<Self>) {
        self.focus_pane(pane);
        if !folder {
            self.files_open(pane, path, cx);
            return;
        }
        let Some(p) = self.files.panes.get_mut(pane) else { return };
        let open = !p.expanded.remove(path);
        if open {
            p.expanded.insert(path.to_owned());
        }
        p.tree_stale = true;
        let unlisted = open && !p.listings.contains_key(path);
        self.log(format!("files {pane}: {} {path}", if open { "expand" } else { "collapse" }));
        if unlisted {
            self.files_list(pane, path);
        }
    }

    /// Open `path`, relative to the pane's folder, in the viewer: read it from wheeld.
    pub(super) fn files_open(&mut self, pane: &str, path: &str, cx: &mut Context<Self>) {
        let Some(p) = self.files.panes.get_mut(pane) else { return };
        if p.open.as_ref().is_some_and(|o| o.path == path) {
            return;
        }
        // Unsaved edits are never thrown away by a click: the person saves or discards them first.
        if let Some(open) = p.open.as_mut().filter(|o| o.dirty) {
            open.asked = Some(path.to_owned());
            open.note = Some(format!("{} has unsaved edits. Save them, or discard them to open {}.", open.path, path.rsplit('/').next().unwrap_or(path)));
            let line = format!("files {pane}: open {path} held: {} has unsaved edits", open.path);
            self.log(line);
            return;
        }
        let size = p.listings.get(parent(path)).and_then(|l| l.iter().find(|e| join(parent(path), &e.name) == path)).map_or(0, |e| e.size);
        p.open = Some(OpenFile::new(path, size));
        self.log(format!("files {pane}: open {path}"));
        // Read no further than the cap: the reply's total says whether the file is longer.
        self.files_get(pane, path, None, Some((0, TEXT_MOST - 1)), cx, |this, pane, path, answer, _| this.on_files_read(pane, path, answer));
    }

    /// Read the open file again after a change on disk, unless it is still the version held.
    fn files_reread(&mut self, pane: &str, cx: &mut Context<Self>) {
        let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()) else { return };
        if open.reading || open.saving {
            open.asked_again = true;
            return;
        }
        open.reading = true;
        let (path, unless) = (open.path.clone(), open.etag.clone());
        self.files_get(pane, &path, unless, Some((0, TEXT_MOST - 1)), cx, |this, pane, path, answer, cx| this.on_files_reread(pane, path, answer, cx));
    }

    fn files_get(&mut self, pane: &str, path: &str, unless: Option<String>, range: Option<(u64, u64)>, cx: &mut Context<Self>,
        then: fn(&mut Self, &str, &str, Result<wheel_proto::fetch::Reply, String>, &mut Context<Self>)) {
        let ask = wheel_proto::fetch::Ask { path: path.to_owned(), pane: Some(pane.to_owned()), unless, range, ..Default::default() };
        let (endpoint, connection, pane, path) = (self.endpoint.clone(), self.files.connection, pane.to_owned(), path.to_owned());
        let (done, answer) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            // An empty file has no first byte to range over: it is read whole.
            let answer = match endpoint.fetch(&ask) {
                Ok(reply) if reply.status == 416 => endpoint.fetch(&wheel_proto::fetch::Ask { range: None, ..ask }),
                answer => answer,
            };
            done.send(answer)
        });
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.files.connection == connection {
                    then(this, &pane, &path, answer, cx);
                    this.files_after_read(&pane, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A read finished: a change that arrived during it asks again now.
    fn files_after_read(&mut self, pane: &str, cx: &mut Context<Self>) {
        let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()) else { return };
        if !open.reading && !open.saving && std::mem::take(&mut open.asked_again) {
            self.files_reread(pane, cx);
        }
    }

    fn on_files_read(&mut self, pane: &str, path: &str, answer: Result<wheel_proto::fetch::Reply, String>) {
        let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()).filter(|o| o.path == path) else { return };
        open.reading = false;
        open.read_ms = Some(open.started.elapsed().as_millis());
        let reply = match answer {
            Ok(reply) if matches!(reply.status, 200 | 206) => reply,
            Ok(reply) => {
                open.shows = Shows::Failed(format!("{} ({})", reply.error(), reply.status));
                let line = format!("files {pane}: read {path} failed: {} {}", reply.status, reply.error());
                self.log(line);
                return;
            }
            Err(error) => {
                open.shows = Shows::Failed(error.clone());
                self.log(format!("files {pane}: read {path} failed: {error}"));
                return;
            }
        };
        let total = reply.total.unwrap_or(reply.body.len() as u64);
        open.size = total;
        open.etag = reply.etag.clone();
        let (shows, text) = read_as(path, &reply.body, total > reply.body.len() as u64);
        open.shows = shows;
        if let Some(text) = text {
            open.cap(total);
            open.saved = text.clone();
            open.pending = Some(text);
        }
        let (shows, read_ms, read_only) = (open.shows.name(), open.read_ms.unwrap_or_default(), open.read_only);
        self.log(format!("files {pane}: read {path}: {} bytes of {total}, {shows}, {read_ms} ms{}", reply.body.len(), if read_only { ", read-only" } else { "" }));
    }

    fn on_files_reread(&mut self, pane: &str, path: &str, answer: Result<wheel_proto::fetch::Reply, String>, cx: &mut Context<Self>) {
        let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()).filter(|o| o.path == path) else { return };
        open.reading = false;
        let reply = match answer {
            Ok(reply) if reply.status == 304 => return,
            Ok(reply) if matches!(reply.status, 200 | 206) => reply,
            // Deleted or moved away: the edits stay, and Save writes the file again.
            Ok(reply) if reply.status == 404 => {
                open.etag = None;
                open.conflict = None;
                open.note = Some(format!("{path} is no longer on disk. Save writes it again."));
                self.log(format!("files {pane}: {path} gone from disk"));
                return;
            }
            Ok(reply) => {
                open.note = Some(format!("The file on disk could not be read: {} ({})", reply.error(), reply.status));
                let line = format!("files {pane}: reread {path} failed: {} {}", reply.status, reply.error());
                self.log(line);
                return;
            }
            Err(error) => {
                self.log(format!("files {pane}: reread {path} failed: {error}"));
                return;
            }
        };
        let total = reply.total.unwrap_or(reply.body.len() as u64);
        let (shows, text) = read_as(path, &reply.body, total > reply.body.len() as u64);
        let editing = matches!(open.shows, Shows::Text | Shows::Markdown);
        let Some(text) = text else {
            // Unsaved edits are never saved over a version that is not text: its version stays
            // unread, so Save is refused (412) and this note says why.
            if editing && open.dirty {
                open.note = Some(format!("{path} on disk is no longer text. Saving would overwrite it, so it is not saved."));
                self.log(format!("files {pane}: {path} changed on disk to non-text under unsaved edits"));
                return;
            }
            open.etag = reply.etag.clone();
            open.size = total;
            // A file already in Quick Look or on the card stays there: its new version shows in place.
            if !matches!(open.shows, Shows::QuickLook | Shows::Card) {
                open.shows = shows;
            }
            open.saved = String::new();
            open.editor = None;
            open.dirty = false;
            let line = format!("files {pane}: {path} changed on disk: now {}", open.shows.name());
            self.log(line);
            return;
        };
        // A file that was not shown as text (binary, failed, loading) is now: it loads whole.
        if !editing {
            open.etag = reply.etag.clone();
            open.shows = shows;
            open.note = None;
            open.cap(total);
            open.saved = text.clone();
            open.pending = Some(text);
            let line = format!("files {pane}: {path} changed on disk: now {}", open.shows.name());
            self.log(line);
            return;
        }
        // Our own save coming back, or a write of the same text: nothing to show.
        if text == open.saved {
            open.etag = reply.etag.clone();
            open.cap(total);
            return;
        }
        // The disk holds what the editor holds: a save whose answer a dropped connection lost.
        if open.dirty && open.editor.as_ref().is_some_and(|e| *e.read(cx).text() == text) {
            open.etag = reply.etag.clone();
            open.cap(total);
            open.saved = text;
            open.dirty = false;
            self.log(format!("files {pane}: {path} on disk matches the editor: saved"));
            return;
        }
        if open.dirty {
            open.conflict = Some(Theirs { text, etag: reply.etag.clone(), total });
            if let Some(diff) = open.diff.as_mut() {
                diff.0 = None;
            }
            self.log(format!("files {pane}: {path} changed on disk under unsaved edits: conflict"));
            return;
        }
        open.etag = reply.etag.clone();
        open.cap(total);
        open.saved = text.clone();
        open.pending = Some(text);
        self.log(format!("files {pane}: {path} changed on disk: reloaded"));
    }

    /// Save the open file: the editor's whole text, guarded by the version read.
    pub(super) fn files_save(&mut self, pane: &str, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()) else {
            self.log(format!("files {pane}: save: no file open"));
            return false;
        };
        let Some(editor) = open.editor.clone().filter(|_| !open.read_only && !open.saving && matches!(open.shows, Shows::Text | Shows::Markdown)) else {
            let line = format!("files {pane}: save {} not sent: editor {}, read-only {}, saving {}, shows {}", open.path, open.editor.is_some(), open.read_only, open.saving, open.shows.name());
            self.log(line);
            return false;
        };
        let text = editor.read(cx).value().to_string();
        open.saving = true;
        let write = wheel_proto::fetch::Put { target: wheel_proto::fetch::pane_target(pane, &open.path), if_match: open.etag.clone(), body: text.clone().into_bytes() };
        let (endpoint, connection, pane, path) = (self.endpoint.clone(), self.files.connection, pane.to_owned(), open.path.clone());
        let started = Instant::now();
        let (done, answer) = futures::channel::oneshot::channel();
        std::thread::spawn(move || done.send(endpoint.put(write)));
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.files.connection == connection {
                    this.on_files_saved(&pane, &path, text, answer, started, cx);
                    this.files_after_read(&pane, cx);
                    this.files_saved_then(&pane);
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    /// Files panes among `panes` whose open file holds unsaved edits, with the line each reads.
    pub(super) fn files_unsaved(&self, panes: &[String]) -> Vec<(String, String)> {
        panes.iter().filter_map(|pane| {
            let open = self.files.panes.get(pane)?.open.as_ref().filter(|o| o.dirty)?;
            Some((pane.clone(), format!("{} has unsaved edits", open.path.rsplit('/').next().unwrap_or(&open.path))))
        }).collect()
    }

    /// Save each of `panes`, then run `run` once every one has saved; a save that is not sent
    /// or fails drops the step, and the pane's note says so.
    pub(super) fn files_save_then(&mut self, panes: Vec<String>, run: super::commands::Pending, cx: &mut Context<Self>) {
        self.files.then = None;
        let mut sent = vec![];
        for pane in panes {
            if !self.files.panes.get(&pane).and_then(|p| p.open.as_ref()).is_some_and(|o| o.dirty) {
                continue;
            }
            if !self.files_save(&pane, cx) {
                if let Some(open) = self.files.panes.get_mut(&pane).and_then(|p| p.open.as_mut()) {
                    open.note = Some(format!("{} could not be saved now, so nothing was closed.", open.path));
                }
                self.log(format!("files {pane}: save before {run:?} not sent: the step is dropped"));
                return;
            }
            sent.push(pane);
        }
        if sent.is_empty() {
            return self.run_pending(run);
        }
        self.log(format!("files: saving {} before {run:?}", sent.join(" ")));
        self.files.then = Some((sent, run));
    }

    /// A save came back: the step waiting on it runs once every pane it waits on is saved.
    fn files_saved_then(&mut self, pane: &str) {
        let Some((waiting, _)) = self.files.then.as_mut().filter(|(w, _)| w.iter().any(|p| p == pane)) else { return };
        let open = self.files.panes.get(pane).and_then(|p| p.open.as_ref());
        if open.is_none_or(|o| o.dirty || o.saving) {
            let (_, run) = self.files.then.take().expect("checked above");
            if let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()).filter(|o| o.note.is_none()) {
                open.note = Some(format!("{} has unsaved edits, so nothing was closed.", open.path));
            }
            self.log(format!("files {pane}: not saved, so {run:?} is dropped"));
            return;
        }
        waiting.retain(|p| p != pane);
        if waiting.is_empty() {
            let (_, run) = self.files.then.take().expect("checked above");
            self.log(format!("files: saved, so {run:?} runs"));
            self.run_pending(run);
        }
    }

    fn on_files_saved(&mut self, pane: &str, path: &str, text: String, answer: Result<wheel_proto::fetch::Reply, String>, started: Instant, cx: &mut Context<Self>) {
        let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()).filter(|o| o.path == path) else { return };
        open.saving = false;
        let ms = started.elapsed().as_millis();
        match answer {
            Ok(reply) if matches!(reply.status, 200 | 201) => {
                open.etag = reply.etag.clone();
                open.saved = text;
                open.conflict = None;
                open.note = None;
                open.dirty = open.editor.as_ref().is_some_and(|e| e.read(cx).value().as_ref() != open.saved);
                let line = format!("files {pane}: saved {path}: {} bytes, {} in {ms} ms", open.saved.len(), reply.status);
                self.log(line);
            }
            // The file moved on since it was read: show theirs beside ours.
            Ok(reply) if reply.status == 412 => {
                open.etag = None;
                open.saved = String::new();
                self.log(format!("files {pane}: save {path} refused: {} (412)", reply.error()));
                self.files_reread(pane, cx);
            }
            Ok(reply) => {
                open.note = Some(format!("Not saved: {} ({})", reply.error(), reply.status));
                let line = format!("files {pane}: save {path} failed: {} {}", reply.status, reply.error());
                self.log(line);
            }
            Err(error) => {
                open.note = Some(format!("Not saved: {error}"));
                self.log(format!("files {pane}: save {path} failed: {error}"));
            }
        }
    }

    /// The person's answer to a file that changed on disk under unsaved edits.
    pub(super) fn files_resolve(&mut self, pane: &str, answer: &str) {
        let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()) else { return };
        let Some(theirs) = open.conflict.as_ref() else { return };
        match answer {
            // The next save writes over theirs.
            "mine" => {
                open.etag = theirs.etag.clone();
                open.saved = theirs.text.clone();
                open.conflict = None;
                open.diff = None;
            }
            "theirs" => {
                let theirs = open.conflict.take().expect("checked above");
                open.cap(theirs.total);
                open.etag = theirs.etag;
                open.saved = theirs.text.clone();
                open.pending = Some(theirs.text);
                open.dirty = false;
                open.diff = None;
            }
            "diff" => {
                open.diff = match open.diff {
                    Some(_) => None,
                    None => Some((None, None)),
                };
            }
            _ => return,
        }
        self.log(format!("files {pane}: conflict answered {answer}"));
    }

    /// Drop the open file's unsaved edits and open the file asked for meanwhile.
    pub(super) fn files_discard(&mut self, pane: &str, cx: &mut Context<Self>) {
        let Some(p) = self.files.panes.get_mut(pane) else { return };
        let Some(asked) = p.open.as_mut().and_then(|o| o.asked.take()) else { return };
        let path = p.open.take().map(|o| o.path).unwrap_or_default();
        self.log(format!("files {pane}: discarded edits to {path}"));
        self.files_open(pane, &asked, cx);
    }

    /// The Markdown file's drawn view or its source.
    pub(super) fn files_toggle_source(&mut self, pane: &str) {
        if let Some(open) = self.files.panes.get_mut(pane).and_then(|p| p.open.as_mut()).filter(|o| o.shows == Shows::Markdown) {
            open.source = !open.source;
            let line = format!("files {pane}: markdown {}", if open.source { "source" } else { "drawn" });
            self.log(line);
        }
    }

    /// Make each open file's editor, and put text read from wheeld into it; needs the window.
    pub(super) fn sync_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<String> = self.files.panes.keys().cloned().collect();
        for pane in panes {
            self.sync_files_tree(&pane, cx);
            let Some(open) = self.files.panes.get_mut(&pane).and_then(|p| p.open.as_mut()) else { continue };
            if !matches!(open.shows, Shows::Text | Shows::Markdown) {
                continue;
            }
            let editor = match &open.editor {
                Some(editor) => editor.clone(),
                None => {
                    let language = open.language.clone();
                    let editor = cx.new(|cx| InputState::new(window, cx).code_editor(language).line_number(true).searchable(true).soft_wrap(false));
                    let key = pane.clone();
                    cx.subscribe_in(&editor, window, move |this: &mut Self, input, event: &InputEvent, _, cx| {
                        if let InputEvent::Change = event
                            && let Some(open) = this.files.panes.get_mut(&key).and_then(|p| p.open.as_mut())
                            && open.editor.as_ref() == Some(input)
                        {
                            if let Some(diff) = open.diff.as_mut() {
                                diff.0 = None;
                            }
                            let dirty = *input.read(cx).text() != open.saved;
                            if dirty != open.dirty {
                                open.dirty = dirty;
                                cx.notify();
                            }
                        }
                    })
                    .detach();
                    open.editor = Some(editor.clone());
                    editor
                }
            };
            if let Some(text) = open.pending.take() {
                editor.update(cx, |state, cx| state.set_value(text, window, cx));
                if open.shown_ms.is_none() {
                    open.shown_ms = Some(open.started.elapsed().as_millis());
                }
            }
            let rope = editor.read(cx).text();
            let head: String = rope.chunks().next().unwrap_or_default().chars().take(200).collect();
            let focused = open.seen.as_ref().is_some_and(|s| s.2);
            open.seen = Some((rope.len(), head, focused));
            // The diff, made when asked and each time theirs or ours changes.
            if let (Some((shown, diff_editor)), Some(theirs)) = (open.diff.as_mut(), open.conflict.as_ref()) {
                if shown.is_none() {
                    let text = diff(&theirs.text, &editor.read(cx).value());
                    let view = diff_editor.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).code_editor("diff").line_number(false)));
                    view.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
                    *shown = Some(text);
                }
            } else {
                open.diff = None;
            }
        }
    }

    /// Whether each open editor holds the keyboard, read after the frame placed it, for `/state`.
    pub(super) fn note_files_focus(&mut self, window: &Window, cx: &App) {
        for open in self.files.panes.values_mut().filter_map(|p| p.open.as_mut()) {
            let focused = open.editor.as_ref().is_some_and(|e| e.read(cx).focus_handle(cx).is_focused(window));
            if let Some(seen) = open.seen.as_mut() {
                seen.2 = focused;
            }
        }
    }

    /// Build the tree's rows again from what is listed and expanded.
    fn sync_files_tree(&mut self, pane: &str, cx: &mut Context<Self>) {
        let Some(p) = self.files.panes.get_mut(pane).filter(|p| p.file.is_none()) else { return };
        let state = p.tree.get_or_insert_with(|| cx.new(|cx| TreeState::new(cx))).clone();
        if !std::mem::take(&mut p.tree_stale) {
            return;
        }
        let items = tree_items(p, "");
        state.update(cx, |t, cx| t.set_items(items, cx));
    }

    /// The editor the keyboard belongs in: the open file's in the focused Files pane.
    pub fn files_input(&self) -> Option<gpui::Entity<InputState>> {
        let pane = self.focus.current.as_ref()?;
        let open = self.files.panes.get(pane)?.open.as_ref()?;
        open.editing().then(|| open.editor.clone()).flatten()
    }

    /// A key down with a Files pane's editor holding the keyboard: ⌘S saves, the app's own chords
    /// go to the window, and every other key is the editor's. Returns whether the window took it.
    pub(super) fn files_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        if k.modifiers.platform && !k.modifiers.shift && !k.modifiers.alt && k.key == "s" {
            self.log(format!("files {}: cmd+s", self.focus.current.as_deref().unwrap_or("-")));
            if let Some(pane) = self.focus.current.clone() {
                self.files_save(&pane, cx);
            }
            return true;
        }
        if editor_takes(k) {
            return false;
        }
        self.key(e, cx)
    }

    /// The pane's body: the tree beside the viewer, or the viewer alone for a one-file pane.
    pub(super) fn files_body(&self, pane: &str, (w, h): (f32, f32), cx: &mut Context<Self>) -> gpui::Div {
        let Some(p) = self.files.panes.get(pane) else {
            return div().w(px(w)).h(px(h));
        };
        let mut row = div().w(px(w)).h(px(h)).flex().flex_row().overflow_hidden().relative();
        let mut viewer_w = w;
        if p.file.is_none() && !p.tree_hidden {
            let tree_w = p.tree_w.map_or(TREE_MOST.min(w * TREE_SHARE), |t| t.clamp(TREE_LEAST, (w - VIEWER_LEAST).max(TREE_LEAST)));
            viewer_w = w - tree_w;
            row = row.child(self.files_tree(pane, p, (tree_w, h), cx)).child(self.files_divider(pane, tree_w, h, cx));
        }
        row.child(self.files_viewer(pane, p, (viewer_w, h), cx))
    }

    /// The grab strip over the tree's right edge: a drag sets the tree's width, a double click collapses it.
    fn files_divider(&self, pane: &str, tree_w: f32, h: f32, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let key = pane.to_owned();
        div().id(gpui::ElementId::Name(format!("files-divider-{pane}").into())).absolute().left(px(tree_w - DIVIDER_GRAB / 2.)).top_0().w(px(DIVIDER_GRAB)).h(px(h)).cursor_col_resize()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.focus_pane(&key);
                if e.click_count >= 2 {
                    this.files_set_tree_hidden(&key, true);
                } else {
                    this.files.tree_drag = Some((key.clone(), f32::from(e.position.x), tree_w));
                }
                cx.notify();
            }))
            .child(recorded(pane, "files-divider", &self.controls))
    }

    /// Collapse the tree, or bring it back.
    pub(super) fn files_set_tree_hidden(&mut self, pane: &str, hidden: bool) {
        if let Some(p) = self.files.panes.get_mut(pane) {
            p.tree_hidden = hidden;
            let line = format!("files {pane}: tree {}", if hidden { "collapsed" } else { "shown" });
            self.log(line);
        }
    }

    /// The divider is dragged to window x `x`.
    pub(super) fn move_files_divider(&mut self, x: f32) {
        if let Some((pane, from, start)) = self.files.tree_drag.clone() && let Some(p) = self.files.panes.get_mut(&pane) {
            p.tree_w = Some((start + x - from).max(TREE_LEAST));
        }
    }

    /// The divider is let go.
    pub(super) fn end_files_divider(&mut self) {
        self.files.tree_drag = None;
    }

    fn files_tree(&self, pane: &str, p: &FilesPane, (w, h): (f32, f32), cx: &mut Context<Self>) -> gpui::Div {
        let col = div().w(px(w)).h(px(h)).flex_none().flex().flex_col().border_r_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).text_size(px(12.5));
        let col = if p.free { col.child(self.files_path_bar(pane, p, cx)) } else { col };
        if let Some(error) = p.errors.get("") {
            return col.child(div().p_2().text_color(rgb(crate::racks::STOPPED)).child(error.clone()));
        }
        let Some(state) = p.tree.clone() else { return col };
        let open = p.open.as_ref().map(|o| o.path.clone());
        let (client, key, controls) = (cx.entity().downgrade(), pane.to_owned(), self.controls.clone());
        // Drawn before the tree, which holds no client to ask for them.
        let folder_icon = title::symbol_image(&self.symbols, "folder.fill", 13., crate::racks::TEXT_TERTIARY);
        let file_icon = title::symbol_image(&self.symbols, "doc", 13., crate::racks::TEXT_TERTIARY);
        col.child(tree(&state, move |ix, entry, _selected, _, _| {
            let item = entry.item();
            let (id, folder) = (item.id.to_string(), item.is_folder());
            let placeholder = item.is_disabled();
            let glyph = match (folder, entry.is_expanded()) {
                (true, true) => "▾",
                (true, false) => "▸",
                (false, _) => "",
            };
            let icon = match (placeholder, folder) {
                (true, _) => None,
                (false, true) => folder_icon.clone(),
                (false, false) => file_icon.clone(),
            };
            let lit = open.as_deref() == Some(id.as_str());
            let label = div().relative().flex().items_center().gap_1().w_full().overflow_hidden().whitespace_nowrap()
                .text_color(rgb(if placeholder { crate::racks::TEXT_TERTIARY } else if lit { crate::racks::TEXT_PRIMARY } else { crate::racks::TEXT_SECONDARY }))
                .child(div().w(px(10.)).flex_none().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(glyph))
                .child(div().w(px(16.)).flex_none().flex().justify_center().children(icon.map(|(image, w, h)| img(ImageSource::Image(image)).w(px(w)).h(px(h)).flex_none())))
                .child(item.label.clone())
                .child(recorded(&key, &format!("files-row:{id}"), &controls));
            let (client, key) = (client.clone(), key.clone());
            ListItem::new(ix).mx(px(4.)).pl(px(4. + 12. * entry.depth() as f32)).py(px(2.)).rounded(px(8.)).when(lit, |l| l.bg(rgb(crate::racks::SELECT_NAVY))).child(label)
                .when(!placeholder, |l| l.on_click(move |_, _, cx| {
                    let (id, key) = (id.clone(), key.clone());
                    let _ = client.update(cx, |this, cx| {
                        this.files_click(&key, &id, folder, cx);
                        cx.notify();
                    });
                }))
        }).size_full())
    }

    /// The tree's top: Up one folder, and the folder as text that a press turns into a field.
    fn files_path_bar(&self, pane: &str, p: &FilesPane, cx: &mut Context<Self>) -> gpui::Div {
        let editing = self.files.path_edit.as_ref().filter(|(edit, _)| edit == pane).map(|(_, draft)| draft.clone());
        let (parent, name) = match p.root.rsplit_once('/') {
            Some((parent, name)) if !name.is_empty() => (if parent.is_empty() { "/" } else { parent }, name),
            _ => ("", "/"),
        };
        let path = match editing {
            Some(draft) => div().flex_1().min_w_0().overflow_hidden().rounded_full().bg(rgb(crate::racks::SURFACE_CONTROL)).px_3().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(self.field_element(&fields::FieldId::FilesPath(pane.to_owned()), &draft)).into_any_element(),
            None => {
                let key = pane.to_owned();
                div().id(gpui::ElementId::Name(format!("files-path-{pane}").into())).relative().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().cursor_text()
                    .rounded_full().bg(rgb(crate::racks::SURFACE_CONTROL)).px_3().py(px(3.))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.focus_pane(&key);
                        this.files_path_start(&key, cx);
                        cx.notify();
                    }))
                    .flex().items_center().gap_2()
                    .child(div().flex_none().max_w_full().overflow_hidden().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(name.to_owned()))
                    .child(div().flex_1().min_w_0().overflow_hidden().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(parent.to_owned()))
                    .child(recorded(pane, "files-path", &self.controls))
                    .into_any_element()
            }
        };
        let mut bar = div().flex_none().flex().flex_col().border_b_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).child(
            div().h(px(BAR_H)).px_2().flex().items_center().gap_2().text_xs()
                .child(self.files_icon_button(pane, "files-up", "arrow.up", if p.root.len() > 1 { "Up one folder" } else { "Already at the top" }, p.root.len() > 1, cx, Self::files_up))
                .child(path),
        );
        if let Some(error) = &p.path_error {
            bar = bar.child(div().px_2().pb_1().text_xs().text_color(rgb(crate::racks::STOPPED)).child(error.clone()));
        }
        bar
    }

    fn files_viewer(&self, pane: &str, p: &FilesPane, (w, h): (f32, f32), cx: &mut Context<Self>) -> gpui::Div {
        let col = div().w(px(w)).h(px(h)).flex().flex_col().overflow_hidden().relative();
        let Some(open) = &p.open else {
            let (folders, files) = p.listings.get("").map_or((0, 0), |l| (l.iter().filter(|e| e.kind == FsKind::Dir).count(), l.iter().filter(|e| e.kind != FsKind::Dir).count()));
            let summary = if p.file.is_none() && p.listings.contains_key("") { format!("{folders} {}, {files} {}", if folders == 1 { "folder" } else { "folders" }, if files == 1 { "file" } else { "files" }) } else { String::new() };
            return col.child(self.files_tree_toggle(pane, p, cx)).child(div().p_3().flex().flex_col().gap_1().text_color(rgb(crate::racks::TEXT_TERTIARY)).child("Choose a file to open it").child(div().text_xs().child(summary)));
        };
        let name = open.path.rsplit('/').next().unwrap_or(&open.path).to_owned();
        let mut bar = div().h(px(BAR_H)).flex_none().px_2().flex().items_center().gap_2().border_b_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).text_xs()
            .children(self.files_tree_toggle_button(pane, p, cx))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(format!("{}{}", open.path, if open.dirty { " ●" } else { "" })));
        if open.shows == Shows::Markdown {
            bar = bar.child(self.files_icon_button(pane, "files-source", if open.source { "doc.richtext" } else { "doc.plaintext" }, if open.source { "Show the rendered page" } else { "Show the Markdown source" }, true, cx, |this, pane, _| this.files_toggle_source(pane)));
        }
        if matches!(open.shows, Shows::Text | Shows::Markdown) {
            let can = open.dirty && !open.read_only && !open.saving;
            bar = bar.child(self.files_icon_button(pane, "files-save", "square.and.arrow.down", if open.saving { "Saving…" } else if open.read_only { "Read-only" } else if open.dirty { "Save (⌘S)" } else { "No unsaved edits" }, can, cx, |this, pane, cx| { this.files_save(pane, cx); }));
        }
        let mut col = col.child(bar);
        if open.conflict.is_some() {
            col = col.child(div().flex_none().px_2().py_1().flex().items_center().gap_2().bg(rgb(crate::racks::SURFACE_RAISED)).text_xs()
                .child(div().flex_1().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(format!("{name} changed on disk and you have unsaved edits.")))
                .child(self.files_button(pane, "files-mine", "Keep Mine", true, cx, |this, pane, _| this.files_resolve(pane, "mine")))
                .child(self.files_button(pane, "files-theirs", "Take Theirs", true, cx, |this, pane, _| this.files_resolve(pane, "theirs")))
                .child(self.files_button(pane, "files-diff", if open.diff.is_some() { "Hide Diff" } else { "Diff" }, true, cx, |this, pane, _| this.files_resolve(pane, "diff"))));
        }
        if let Some(note) = &open.note {
            col = col.child(div().flex_none().px_2().py_1().flex().items_center().gap_2().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY))
                .child(div().flex_1().child(note.clone()))
                .children(open.asked.is_some().then(|| self.files_button(pane, "files-discard", "Discard Changes", true, cx, |this, pane, cx| this.files_discard(pane, cx)))));
        }
        let body = div().flex_1().min_h(px(0.)).w_full().overflow_hidden();
        let body = match (&open.shows, &open.diff) {
            (_, Some((_, Some(view)))) => body.child(Input::new(view).appearance(false).disabled(true).h_full().font_family("Menlo").text_size(px(12.))),
            (Shows::Loading, _) => body.p_3().text_color(rgb(crate::racks::TEXT_TERTIARY)).child("Loading…"),
            (Shows::Failed(error), _) => body.p_3().text_color(rgb(crate::racks::STOPPED)).child(error.clone()),
            (Shows::Binary, _) => body,
            (Shows::QuickLook, _) => {
                let cell = open.body.clone();
                let client = cx.entity().downgrade();
                // Where the body drew is where the Quick Look view goes, on the next frame.
                let mark = gpui::canvas(move |b, _, cx| {
                    let now = [f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)];
                    if cell.get() != Some(now) {
                        cell.set(Some(now));
                        let client = client.clone();
                        cx.defer(move |cx| {
                            client.update(cx, |_, cx| cx.notify()).ok();
                        });
                    }
                }, |_, _, _, _| ()).absolute().top_0().left_0().size_full();
                let body = body.relative().child(mark);
                if open.local.is_none() { body.p_3().text_color(rgb(crate::racks::TEXT_TERTIARY)).child("Loading…") } else { body }
            }
            (Shows::Card, _) => body.p_3().child(self.files_card(pane, p, open, &name, cx)),
            (Shows::Image, _) => body.p_2().child(self.files_blocks(pane, p, &[Block::Image { src: join(&p.root, &open.path), alt: name.clone() }], cx)),
            (Shows::Markdown, _) if !open.source => body.child(div().id(gpui::ElementId::Name(format!("files-md-{pane}").into())).size_full().overflow_y_scroll().p_3()
                .child(self.files_blocks(pane, p, &open.markdown_blocks(cx), cx))),
            _ => match &open.editor {
                Some(editor) => body.child(Input::new(editor).appearance(false).disabled(open.read_only).h_full().font_family("Menlo").text_size(px(12.))),
                None => body,
            },
        };
        col.child(body)
    }

    /// The card for a file Quick Look cannot show: its name, size, type and date, Open and Download.
    fn files_card(&self, pane: &str, p: &FilesPane, open: &OpenFile, name: &str, cx: &mut Context<Self>) -> gpui::Div {
        let modified = p.listings.get(parent(&open.path)).and_then(|l| l.iter().find(|e| join(parent(&open.path), &e.name) == open.path)).and_then(|e| e.modified);
        let row = |label: &str, value: String| div().flex().gap_2()
            .child(div().w(px(64.)).flex_none().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(label.to_owned()))
            .child(div().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(value));
        let mut card = div().flex().flex_col().gap_1().p_3().max_w(px(420.)).rounded_md().border_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).text_xs()
            .child(div().pb_1().text_sm().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(name.to_owned()))
            .child(row("Size", size_text(open.size)))
            .child(row("Type", open.type_name.clone().unwrap_or_else(|| "Binary file".into())));
        if let Some(ms) = modified {
            card = card.child(row("Modified", crate::appkit::quick_look::date(ms)));
        }
        card = card.child(div().pt_2().flex().gap_2()
            .child(self.files_button(pane, "files-card-open", "Open", !open.copying, cx, |this, pane, cx| this.files_open_in_app(pane, cx)))
            .child(self.files_button(pane, "files-card-download", "Download", !open.copying, cx, |this, pane, cx| this.files_copy(pane, Then::Download, cx))));
        match &open.downloaded {
            Some(Ok(path)) => card.child(div().pt_1().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("Downloaded to {path}"))),
            Some(Err(error)) => card.child(div().pt_1().text_color(rgb(crate::racks::STOPPED)).child(format!("Not downloaded: {error}"))),
            None => card,
        }
    }

    /// `blocks` drawn as a chat reply's are, with relative pictures read against the file's folder.
    fn files_blocks(&self, pane: &str, p: &FilesPane, blocks: &[Block], cx: &mut Context<Self>) -> gpui::Div {
        let dir = p.open.as_ref().map(|o| join(&p.root, parent(&o.path))).unwrap_or_else(|| p.root.clone());
        let mut texts = Texts { agent: format!("files:{pane}"), row: 0, next: 0, selection: None, hover: None, drawn: &self.drawn, kept: None, images: &self.images, dir, diagrams: &self.diagrams, diagram: 0, charts: &self.charts, chart: 0 };
        let mut col = div().flex().flex_col().gap_1().text_color(rgb(crate::racks::TEXT_PRIMARY));
        for block in blocks {
            col = col.child(block_el(block, &mut texts, &self.highlights, cx));
        }
        col
    }

    fn files_button(&self, pane: &str, id: &'static str, label: &str, enabled: bool, cx: &mut Context<Self>, act: fn(&mut Self, &str, &mut Context<Self>)) -> gpui::Stateful<gpui::Div> {
        let key = pane.to_owned();
        div().id(gpui::ElementId::Name(format!("{id}-{pane}").into())).relative().flex_none().px_2().py(px(1.)).rounded_sm().border_1().border_color(rgb(crate::racks::LINE_HAIRLINE))
            .text_color(rgb(if enabled { crate::racks::TEXT_PRIMARY } else { crate::racks::TEXT_TERTIARY }))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED))).on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.focus_pane(&key);
                act(this, &key, cx);
                cx.notify();
            })))
            .child(label.to_owned())
            .child(recorded(pane, id, &self.controls))
    }

    /// A round icon button (an SF Symbol) with a tooltip, dimmed and inert while `enabled` is false.
    /// The button that collapses the tree or brings it back; a one-file pane has no tree.
    fn files_tree_toggle_button(&self, pane: &str, p: &FilesPane, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        (p.file.is_none()).then(|| self.files_icon_button(pane, "files-tree", "sidebar.left", if p.tree_hidden { "Show the folder tree" } else { "Hide the folder tree" }, true, cx, |this, pane, _| {
            let hidden = this.files.panes.get(pane).is_some_and(|p| p.tree_hidden);
            this.files_set_tree_hidden(pane, !hidden);
        }))
    }

    /// The viewer's strip holding only the tree button, when no file is open.
    fn files_tree_toggle(&self, pane: &str, p: &FilesPane, cx: &mut Context<Self>) -> gpui::Div {
        div().h(px(BAR_H)).flex_none().px_2().flex().items_center().children(self.files_tree_toggle_button(pane, p, cx))
    }

    fn files_icon_button(&self, pane: &str, id: &'static str, symbol: &str, tip: &str, enabled: bool, cx: &mut Context<Self>, act: fn(&mut Self, &str, &mut Context<Self>)) -> gpui::Stateful<gpui::Div> {
        let key = pane.to_owned();
        let colour = if enabled { crate::racks::TEXT_PRIMARY } else { crate::racks::TEXT_TERTIARY };
        let icon = self.symbol(symbol, 13., colour).unwrap_or_else(|| div().text_xs().child(symbol.to_owned()).into_any_element());
        div().id(gpui::ElementId::Name(format!("{id}-{pane}").into())).relative().flex_none().w(px(24.)).h(px(24.)).flex().items_center().justify_center().rounded_full()
            .tooltip(crate::tooltip::tip(tip))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_CONTROL))).on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.focus_pane(&key);
                act(this, &key, cx);
                cx.notify();
            })))
            .child(icon)
            .child(recorded(pane, id, &self.controls))
    }

    /// A Files pane's state for `/state`: what is listed and open, and where the rows and buttons are.
    pub(super) fn files_json(&self, pane: &str) -> serde_json::Value {
        let Some(p) = self.files.panes.get(pane) else { return serde_json::Value::Null };
        let frames: serde_json::Map<String, serde_json::Value> = self.controls.borrow().iter().filter(|c| c.agent == pane && c.id.starts_with("files"))
            .map(|c| (c.id.clone(), serde_json::json!([f32::from(c.bounds.origin.x), f32::from(c.bounds.origin.y), f32::from(c.bounds.size.width), f32::from(c.bounds.size.height)])))
            .collect();
        serde_json::json!({
            "root": p.root, "file": p.file, "watched": p.watched == Some(self.files.connection),
            "listings": p.listings.iter().map(|(dir, entries)| (dir.clone(), entries.iter().map(|e| serde_json::json!({"name": e.name, "kind": match e.kind { FsKind::Dir => "dir", FsKind::File => "file", FsKind::Other => "other" }, "size": e.size})).collect::<serde_json::Value>())).collect::<serde_json::Map<_, _>>(),
            "errors": p.errors, "expanded": p.expanded, "path_error": p.path_error, "tree_hidden": p.tree_hidden, "tree_w": p.tree_w,
            "path_edit": self.files.path_edit.as_ref().filter(|(edit, _)| edit == pane).map(|(_, draft)| draft),
            "open": p.open.as_ref().map(|o| serde_json::json!({
                "path": o.path, "shows": o.shows.name(), "error": match &o.shows { Shows::Failed(e) => Some(e.clone()), _ => None },
                "language": o.language, "size": o.size, "etag": o.etag, "dirty": o.dirty, "read_only": o.read_only, "note": o.note,
                "conflict": o.conflict.is_some(), "diff": o.diff.as_ref().and_then(|(text, _)| text.clone()), "source": o.source, "saving": o.saving,
                "text_len": o.seen.as_ref().map(|s| s.0), "text_head": o.seen.as_ref().map(|s| s.1.clone()), "editor_focused": o.seen.as_ref().is_some_and(|s| s.2),
                "read_ms": o.read_ms, "shown_ms": o.shown_ms, "type": o.type_name, "local": o.local.as_ref().map(|l| l.0.clone()),
                "downloaded": o.downloaded.as_ref().map(|d| match d { Ok(path) => serde_json::json!({"path": path}), Err(e) => serde_json::json!({"error": e}) }),
            })),
            "frames": frames,
            "quick_look": self.files.looks.get(&format!("{pane}#quicklook")).map(|_| self.native.embed_facts(&format!("{pane}#quicklook"))),
        })
    }
}

impl OpenFile {
    /// The Markdown's blocks: of the editor's text, which holds unsaved edits, else the one read.
    fn markdown_blocks(&self, cx: &App) -> Rc<Vec<Block>> {
        let text = self.editor.as_ref().map(|e| e.read(cx).value().to_string()).unwrap_or_else(|| self.saved.clone());
        let mut drawn = self.drawn_md.borrow_mut();
        match drawn.as_ref() {
            Some((source, blocks)) if *source == text => blocks.clone(),
            _ => {
                let blocks = Rc::new(markdown::parse(&text));
                *drawn = Some((text, blocks.clone()));
                blocks
            }
        }
    }
}

/// The tree's items under `dir`: each folder with its listed entries, or one row saying it is
/// being listed (gpui-component's tree draws an item as a folder only when it has children).
fn tree_items(p: &FilesPane, dir: &str) -> Vec<TreeItem> {
    let Some(entries) = p.listings.get(dir) else { return vec![] };
    // wheeld sends folders first, each group by name; dot-entries go to the end of their group.
    let mut entries: Vec<&FsEntry> = entries.iter().collect();
    entries.sort_by_key(|e| (e.kind != FsKind::Dir, e.name.starts_with('.')));
    entries.into_iter().map(|e| {
        let path = join(dir, &e.name);
        match e.kind {
            FsKind::Dir => {
                let children = match p.listings.get(&path) {
                    Some(list) if list.is_empty() => vec![TreeItem::new(format!("{path}/\u{0}empty"), "Empty").disabled(true)],
                    Some(_) => tree_items(p, &path),
                    None => match p.errors.get(&path) {
                        Some(error) => vec![TreeItem::new(format!("{path}/\u{0}error"), error.clone()).disabled(true)],
                        None => vec![TreeItem::new(format!("{path}/\u{0}loading"), "Loading…").disabled(true)],
                    },
                };
                TreeItem::new(path.clone(), e.name.clone()).expanded(p.expanded.contains(&path)).children(children)
            }
            _ => TreeItem::new(path, e.name.clone()),
        }
    }).collect()
}

#[cfg(test)]
mod window_tests {
    //! The Files pane in a real window: keys go through GPUI's own dispatch.
    use super::*;
    use crate::layout::{Leaf, Space, Tree};
    use gpui::{TestAppContext, VisualTestContext};

    fn rig(cx: &mut TestAppContext) -> (VisualTestContext, ClientWindow) {
        let dir = std::env::temp_dir().join(format!("wheel-files-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("token"), "t").unwrap();
        let endpoint = Endpoint::new("ws://127.0.0.1:1/ws", &dir.join("token")).unwrap();
        let (out, _sent) = crate::daemon::Outbox::detached();
        let leaf = Leaf { id: "p1".into(), kind: "files".into(), label: "/tmp".into(), term: None, url: None, scope: None, agent: None, harness: None, name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false, program: None, files: Some(("/tmp".into(), None, false)) };
        let window = cx.update(|cx| {
            crate::init(cx);
            let native = Native::new();
            ClientWindow::open(cx, gpui::WindowOptions::default(), move |_, cx| {
                cx.new(|cx| {
                    let mut client = Client::new(native, true, "test".into(), out, endpoint, None, None, cx.focus_handle());
                    client.spaces = vec![Space { id: "s1".into(), name: "s1".into(), dirs: Default::default(), root: Tree::Pane(leaf), status: None, popped: vec![], backgrounded: vec![], frames: Default::default(), background: false, muted: false }];
                    client.space_id = Some("s1".into());
                    client.focus.current = Some("p1".into());
                    client
                })
            })
            .unwrap()
        });
        let any: gpui::AnyWindowHandle = window.into();
        let mut cx = VisualTestContext::from_window(any, cx);
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear());
        (cx, window)
    }

    /// Put `text` in the pane's viewer as if wheeld had sent it for `path`.
    fn open_text(cx: &mut VisualTestContext, window: &ClientWindow, path: &str, text: String) {
        window.update(cx, |c, _, _| {
            let p = c.files.panes.get_mut("p1").expect("the pane's state");
            let mut open = OpenFile::new(path, text.len() as u64);
            open.shows = Shows::Text;
            open.reading = false;
            open.etag = Some("\"v1\"".into());
            open.saved = text.clone();
            open.pending = Some(text);
            p.open = Some(open);
        }).unwrap();
    }

    #[gpui::test]
    fn cmd_s_in_the_editor_saves(cx: &mut TestAppContext) {
        let (mut cx, window) = rig(cx);
        open_text(&mut cx, &window, "a.rs", "fn main() {}\n".into());
        cx.update(|window, cx| window.draw(cx).clear());
        cx.update(|window, cx| window.draw(cx).clear());
        let focused = window.update(&mut cx, |c, w, cx| c.files_input().is_some_and(|e| gpui::Focusable::focus_handle(e.read(cx), cx).is_focused(w))).unwrap();
        assert!(focused, "the editor holds the keyboard");
        cx.simulate_input("x");
        cx.update(|window, cx| window.draw(cx).clear());
        let dirty = window.update(&mut cx, |c, _, _| c.files.panes["p1"].open.as_ref().unwrap().dirty).unwrap();
        assert!(dirty, "typing marks it unsaved");
        // The save's answer comes from a real thread, which the test scheduler must allow.
        cx.executor().allow_parking();
        cx.simulate_keystrokes("cmd-s");
        // The save goes out on its own thread to the rig's wheeld, which refuses it: until that
        // answer the file reads as saving, and after it the note says it was not saved.
        let (saving, note) = window.update(&mut cx, |c, _, _| { let o = c.files.panes["p1"].open.as_ref().unwrap(); (o.saving, o.note.clone()) }).unwrap();
        assert!(saving || note.as_deref().is_some_and(|n| n.starts_with("Not saved")), "cmd-s sends the save: saving {saving}, note {note:?}");
    }

    #[gpui::test]
    fn a_reread_matching_the_editor_is_saved_and_any_other_text_is_a_conflict(cx: &mut TestAppContext) {
        let (mut cx, window) = rig(cx);
        open_text(&mut cx, &window, "a.rs", "fn main() {}\n".into());
        cx.update(|window, cx| window.draw(cx).clear());
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_input("x");
        cx.update(|window, cx| window.draw(cx).clear());
        let reply = |body: &str, tag: &str| Ok(wheel_proto::fetch::Reply { status: 200, path: None, mime: None, etag: Some(tag.into()), total: Some(body.len() as u64), body: body.as_bytes().to_vec() });
        let state = |c: &Client| { let o = c.files.panes["p1"].open.as_ref().unwrap(); (o.dirty, o.conflict.is_some(), o.etag.clone()) };
        let mine = window.update(&mut cx, |c, _, cx| c.files_input().unwrap().read(cx).value().to_string()).unwrap();
        let after = window.update(&mut cx, |c, _, cx| { c.on_files_reread("p1", "a.rs", reply(&mine, "\"v2\""), cx); state(c) }).unwrap();
        assert_eq!(after, (false, false, Some("\"v2\"".into())), "the disk holds the editor's text: a save whose answer was lost");
        cx.simulate_input("y");
        cx.update(|window, cx| window.draw(cx).clear());
        let after = window.update(&mut cx, |c, _, cx| { c.on_files_reread("p1", "a.rs", reply("other\n", "\"v3\""), cx); state(c) }).unwrap();
        assert_eq!((after.0, after.1), (true, true), "another text under unsaved edits raises the bar");
    }

    #[gpui::test]
    #[ignore = "measures: cargo test --release --lib files::window_tests::five_mb -- --ignored --nocapture"]
    fn five_mb_of_rust_into_the_editor(cx: &mut TestAppContext) {
        let (mut cx, window) = rig(cx);
        let line = "pub fn f_000000(x: u64) -> u64 { x.wrapping_mul(31).wrapping_add(7) } // padding padding\n";
        let text: String = line.repeat(5 * 1024 * 1024 / line.len());
        for (name, path) in [("rust", "big.rs"), ("plain", "big.txt")] {
            open_text(&mut cx, &window, path, text.clone());
            let started = Instant::now();
            cx.update(|window, cx| window.draw(cx).clear());
            let first = started.elapsed();
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear());
            eprintln!("{name}: first frame {first:?}, settled {:?}", started.elapsed());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn the_editor_keeps_typing_and_editing_chords_and_the_window_keeps_its_own() {
        let k = |s: &str| gpui::Keystroke::parse(s).unwrap();
        for key in ["a", "shift-a", "enter", "tab", "escape", "up", "alt-left", "ctrl-a", "cmd-z", "cmd-shift-z", "cmd-f", "cmd-a"] {
            assert!(editor_takes(&k(key)), "{key}");
        }
        for key in ["cmd-t", "cmd-w", "cmd-k", "cmd-1"] {
            assert!(!editor_takes(&k(key)), "{key}");
        }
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
        let mut open = OpenFile::new("a.log", 0);
        open.cap(TEXT_MOST + 1);
        assert!(open.read_only && open.note.as_deref().is_some_and(|n| n.starts_with("Read-only")));
        open.cap(TEXT_MOST);
        assert!(!open.read_only && open.note.is_none());
        open.note = Some("Not saved: refused (500)".into());
        open.cap(10);
        assert_eq!(open.note.as_deref(), Some("Not saved: refused (500)"), "a note that is not the cap's stays");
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
            move |ask: &wheel_proto::fetch::Ask| {
                reads.set(reads.get() + 1);
                let (a, b) = ask.range.unwrap();
                let end = (b + 1).min(data.len() as u64);
                let tag = if tag == "moves" && a > 0 { "\"v2\"" } else { "\"v1\"" };
                Ok(wheel_proto::fetch::Reply { status: 206, path: None, mime: None, etag: Some(tag.into()), total: Some(data.len() as u64), body: data[a as usize..end as usize].to_vec() })
            }
        };
        let ask = wheel_proto::fetch::Ask { path: "b.bin".into(), pane: Some("p1".into()), ..Default::default() };
        assert_eq!(copy_in_ranges(&serve("still"), ask.clone(), None, &target, &|| true), Ok(Some("\"v1\"".into())));
        assert_eq!(reads.get(), 3, "three reads of at most 8 MB");
        assert_eq!(std::fs::read(&target).unwrap(), data);
        // A copy still at the host's version is not read again.
        let unchanged = |ask: &wheel_proto::fetch::Ask| {
            reads.set(reads.get() + 1);
            assert_eq!(ask.unless.as_deref(), Some("\"v1\""));
            Ok(wheel_proto::fetch::Reply { status: 304, path: None, mime: None, etag: Some("\"v1\"".into()), total: None, body: vec![] })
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
    fn the_highlight_theme_parses() {
        assert!(highlight_theme().style.syntax.keyword.is_some());
    }

    #[test]
    fn the_diff_shows_theirs_against_yours() {
        let text = diff("one\ntwo\n", "one\nTWO\n");
        assert!(text.contains("-two") && text.contains("+TWO"), "{text}");
    }
}
