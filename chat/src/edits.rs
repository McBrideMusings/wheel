//! The files a turn changed, the lines that changed in each, and the card that lists them.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use crate::rows::ChatRow;

/// One changed line of a file: removed from the old text, or added in the new.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct DiffLine {
    pub text: String,
    pub added: bool,
}

/// One file a turn changed, with the lines that changed in it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct TurnEditedFile {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    pub changes: Vec<DiffLine>,
}

/// Lines added and removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, uniffi::Record)]
pub struct LineCounts {
    pub added: u32,
    pub removed: u32,
}

/// The row that folds the files past `chat.edits.shown`: `… 17 more files` and their lines.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct EditsRest {
    pub count: u32,
    pub added: u32,
    pub removed: u32,
    pub words: String,
}

/// The card that ends a finished turn which edited files.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct EditsSummary {
    /// `Edited 2 files`.
    pub title: String,
    /// The lines every file added and removed.
    pub added: u32,
    pub removed: u32,
    /// Every file, in the order it was first changed.
    pub files: Vec<TurnEditedFile>,
    /// How many of `files` the card lists.
    pub listed: u32,
    /// The fold row under the listed files; none when every file is listed.
    pub rest: Option<EditsRest>,
    /// The person listed every file past the fold, so the card offers "Show fewer".
    pub show_fewer: bool,
}

/// Above this many cells the line-by-line table is not built: the whole old text counts as
/// removed and the whole new text as added.
const TABLE_LIMIT: usize = 4_000_000;

fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        parts.pop();
    }
    parts
}

/// The lines that differ between `old` (none for a new file) and `new`, in file order, with the
/// lines both share dropped.
pub(crate) fn changes(old: Option<&str>, new: &str) -> Vec<DiffLine> {
    let a = lines(old.unwrap_or(""));
    let b = lines(new);
    let mut start = 0;
    while start < a.len() && start < b.len() && a[start] == b[start] {
        start += 1;
    }
    let (mut end_a, mut end_b) = (a.len(), b.len());
    while end_a > start && end_b > start && a[end_a - 1] == b[end_b - 1] {
        end_a -= 1;
        end_b -= 1;
    }
    let x = &a[start..end_a];
    let y = &b[start..end_b];
    let line = |text: &str, added| DiffLine { text: text.to_owned(), added };
    if x.len() * y.len() > TABLE_LIMIT {
        return x.iter().map(|t| line(t, false)).chain(y.iter().map(|t| line(t, true))).collect();
    }
    // Longest common subsequence over the middle that differs.
    let width = y.len() + 1;
    let mut table = vec![0u32; (x.len() + 1) * width];
    for i in (0..x.len()).rev() {
        for j in (0..y.len()).rev() {
            table[i * width + j] = if x[i] == y[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < x.len() || j < y.len() {
        if i < x.len() && j < y.len() && x[i] == y[j] {
            i += 1;
            j += 1;
        } else if i < x.len() && (j == y.len() || table[(i + 1) * width + j] >= table[i * width + j + 1]) {
            out.push(line(x[i], false));
            i += 1;
        } else {
            out.push(line(y[j], true));
            j += 1;
        }
    }
    out
}

/// Line counts by a hash of the two texts. A row redraws as its call streams, so the table runs
/// once per pair of texts.
static COUNTS: Mutex<Option<HashMap<u64, LineCounts>>> = Mutex::new(None);
const COUNTS_LIMIT: usize = 512;

/// The lines added and removed going from `old` to `new`.
pub(crate) fn counts(old: Option<&str>, new: &str) -> LineCounts {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    old.hash(&mut hasher);
    new.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(hit) = COUNTS.lock().unwrap().as_ref().and_then(|cache| cache.get(&key)) {
        return *hit;
    }
    let found = changes(old, new);
    let added = found.iter().filter(|l| l.added).count() as u32;
    let result = LineCounts { added, removed: found.len() as u32 - added };
    let mut cache = COUNTS.lock().unwrap();
    let cache = cache.get_or_insert_with(HashMap::new);
    if cache.len() >= COUNTS_LIMIT {
        cache.clear();
    }
    cache.insert(key, result);
    result
}

/// The files the calls in `rows` changed, in the order they were first changed. Several edits to
/// one file add up to one entry. A failed call changed nothing.
pub(crate) fn files(rows: &[ChatRow]) -> Vec<TurnEditedFile> {
    let mut files: Vec<TurnEditedFile> = Vec::new();
    for (path, old, new) in rows.iter().flat_map(ChatRow::diffs) {
        let found = changes(old, new);
        if found.is_empty() {
            continue;
        }
        let added = found.iter().filter(|l| l.added).count() as u32;
        let removed = found.len() as u32 - added;
        if let Some(file) = files.iter_mut().find(|f| f.path == path) {
            file.added += added;
            file.removed += removed;
            file.changes.extend(found);
        } else {
            files.push(TurnEditedFile { path: path.to_owned(), added, removed, changes: found });
        }
    }
    files
}

/// The lines the calls in `rows` added and removed, counted once per pair of texts.
#[uniffi::export]
pub fn edit_totals(rows: Vec<ChatRow>) -> LineCounts {
    totals(&rows)
}

pub(crate) fn totals(rows: &[ChatRow]) -> LineCounts {
    let mut total = LineCounts::default();
    for (_, old, new) in rows.iter().flat_map(ChatRow::diffs) {
        let c = counts(old, new);
        total.added += c.added;
        total.removed += c.removed;
    }
    total
}

/// Whether any call in `rows` changed a file: the cheap question a layout asks, with no diff.
pub(crate) fn any(rows: &[ChatRow]) -> bool {
    rows.iter().flat_map(ChatRow::diffs).any(|(_, old, new)| old != Some(new))
}

fn files_word(count: u32) -> &'static str {
    if count == 1 { "file" } else { "files" }
}

/// The card for the turn whose rows are `rows`: `shown` files listed and the rest folded, or
/// every file when `all`.
#[uniffi::export]
pub fn edits_summary(rows: Vec<ChatRow>, shown: u32, all: bool) -> EditsSummary {
    card(files(&rows), shown, all)
}

pub(crate) fn card(files: Vec<TurnEditedFile>, shown: u32, all: bool) -> EditsSummary {
    let count = files.len() as u32;
    let folded = count > shown && !all;
    let rest = folded.then(|| {
        let tail = &files[shown as usize..];
        let n = tail.len() as u32;
        EditsRest {
            count: n,
            added: tail.iter().map(|f| f.added).sum(),
            removed: tail.iter().map(|f| f.removed).sum(),
            words: format!("… {n} more {}", files_word(n)),
        }
    });
    EditsSummary {
        title: format!("Edited {count} {}", files_word(count)),
        added: files.iter().map(|f| f.added).sum(),
        removed: files.iter().map(|f| f.removed).sum(),
        listed: if folded { shown } else { count },
        rest,
        show_fewer: all && count > shown,
        files,
    }
}
