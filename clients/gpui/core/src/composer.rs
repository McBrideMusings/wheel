//! What the composer adds to typing: the agent's command list opened by its prefix
//! (`Composer.swift` with WheelKit's `SkillSearch`), which message Esc or Up takes back
//! (`AgentChat.takeBack`), and the files it holds for the next message (`ComposerAttachments`).
use std::path::{Path, PathBuf};
use wheel_proto::SkillInfo;

/// One command the list offers: its name without the prefix and what it does, when known.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub name: String,
    pub description: String,
}

/// The character that starts a command in a harness's composer: `/` for Claude, `$` for Codex.
/// None for a harness with no command syntax Wheel knows.
pub fn prefix(harness: &str) -> Option<char> {
    match harness {
        "claude" => Some('/'),
        "codex" => Some('$'),
        _ => None,
    }
}

/// Where the command being typed starts in `draft`: the last `prefix` that opens the draft or
/// follows whitespace, when no whitespace comes after it. None once the name is finished or the
/// draft ends in no such word.
fn command_start(draft: &str, prefix: char) -> Option<usize> {
    let word = draft.char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8());
    draft[word..].starts_with(prefix).then_some(word)
}

/// The query when `draft` ends in a command being typed (see `command_start`).
pub fn query(draft: &str, prefix: char) -> Option<&str> {
    command_start(draft, prefix).map(|at| &draft[at + prefix.len_utf8()..])
}

/// The commands the list offers for `harness`. Claude's are the ones its session says it accepts
/// (`agent_commands`), described from the skills in its home; none until the session has said.
/// Every other harness offers the skills in its home (`AgentChat.accepted`).
pub fn offered(harness: &str, skills: &[SkillInfo], commands: Option<&[String]>) -> Vec<Command> {
    if harness != "claude" {
        return skills.iter().map(Command::from).collect();
    }
    let mut names: Vec<&String> = commands.unwrap_or_default().iter().collect();
    names.sort();
    names.dedup();
    names.into_iter().map(|n| skills.iter().find(|s| &s.name == n).map(Command::from).unwrap_or_else(|| Command { name: n.clone(), description: String::new() })).collect()
}

impl From<&SkillInfo> for Command {
    fn from(s: &SkillInfo) -> Self {
        Command { name: s.name.clone(), description: s.description.clone() }
    }
}

/// The commands `query` matches, best first. Every query letter must appear in a name in order:
/// a name that starts with the query, then one that contains it, then a looser in-order match
/// with fewer letters between; a description containing the query matches last. An empty query
/// lists every command by name.
pub fn rank(query: &str, commands: &[Command]) -> Vec<Command> {
    let q = query.to_lowercase();
    let mut scored: Vec<(usize, &Command)> = commands.iter().filter_map(|c| {
        let name = c.name.to_lowercase();
        let score = if q.is_empty() || name.starts_with(&q) {
            0
        } else if name.contains(&q) {
            1
        } else if let Some(gaps) = gaps(&q, &name) {
            2 + gaps
        } else if c.description.to_lowercase().contains(&q) {
            1000
        } else {
            return None;
        };
        Some((score, c))
    }).collect();
    scored.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
    scored.into_iter().map(|(_, c)| c.clone()).collect()
}

/// How many letters of `name` sit between the first and last matched letter beyond the query's
/// own, when every letter of `q` appears in order; none when one does not.
fn gaps(q: &str, name: &str) -> Option<usize> {
    let chars: Vec<char> = name.chars().collect();
    let (mut at, mut first, mut last) = (0, None, 0);
    for ch in q.chars() {
        let hit = at + chars[at..].iter().position(|c| *c == ch)?;
        first.get_or_insert(hit);
        last = hit;
        at = hit + 1;
    }
    Some(first.map_or(0, |f| last + 1 - f - q.chars().count()))
}

/// The list's state for one composer. Any change to the draft starts the highlight and the
/// arrows' choice over (`edited`), so Return sends a built-in such as `/clear` as typed until the
/// arrows have chosen; Tab always accepts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picker {
    highlighted: usize,
    chosen: bool,
    /// A draft the person shut the list on with Esc; the list stays shut until it changes.
    dismissed: Option<String>,
}

impl Picker {
    /// The rows the list shows for `draft`: empty when it is shut or nothing matches.
    pub fn matches(&self, draft: &str, prefix: Option<char>, commands: &[Command]) -> Vec<Command> {
        match prefix.and_then(|p| query(draft, p)) {
            Some(q) if self.dismissed.as_deref() != Some(draft) => rank(q, commands),
            _ => vec![],
        }
    }

    /// Whether Esc shut the list for exactly this draft.
    pub fn is_shut(&self, draft: &str) -> bool {
        self.dismissed.as_deref() == Some(draft)
    }

    /// The highlighted row among `count`.
    pub fn highlighted(&self, count: usize) -> usize {
        self.highlighted.min(count.saturating_sub(1))
    }

    /// Whether the arrows chose the highlighted row since the draft last changed.
    pub fn chosen(&self) -> bool {
        self.chosen
    }

    /// The draft changed: the first row is highlighted and nothing is chosen.
    pub fn edited(&mut self) {
        self.highlighted = 0;
        self.chosen = false;
    }

    /// Down or Up over `count` rows, wrapping at the ends.
    pub fn step(&mut self, count: usize, down: bool) {
        if count == 0 {
            return;
        }
        let at = self.highlighted(count);
        self.highlighted = if down { (at + 1) % count } else { (at + count - 1) % count };
        self.chosen = true;
    }

    /// Esc on an open list: shut it for this draft.
    pub fn dismiss(&mut self, draft: &str) {
        self.dismissed = Some(draft.to_owned());
    }
}

/// The draft a command picked from the list leaves: the typed command word replaced by the
/// prefix, the name and a space, the text before it kept.
pub fn accepted(draft: &str, prefix: char, command: &Command) -> String {
    let at = command_start(draft, prefix).unwrap_or(draft.len());
    format!("{}{prefix}{} ", &draft[..at], command.name)
}

/// The message Esc or Up in an empty composer takes back: the running turn's while it has said
/// nothing, else, while no turn runs, the last queued one (its `turn_start` is on its way). None
/// while a turn runs and has answered.
pub fn take_back_target(unanswered: Option<u64>, busy: bool, queued: &[u64]) -> Option<u64> {
    unanswered.or_else(|| if busy { None } else { queued.last().copied() })
}

/// The draft after a taken-back message's text comes back: alone in an empty draft, else after
/// what is there on a line of its own.
pub fn restored(draft: &str, text: &str) -> String {
    if draft.is_empty() { text.to_owned() } else { format!("{draft}\n{text}") }
}

/// What the round button at the right of the composer's lower row does (wheel-eg4e.19.31).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightButton {
    /// The agent works: stop its turn, as Esc does.
    Stop,
    /// Something to send: the draft or attached files.
    Send,
    /// Nothing typed and the agent idle: open voice mode.
    Voice,
    /// Nothing typed, the agent idle and wheeld without voice mode's ops: a dimmed Send.
    Idle,
}

/// The round button for an agent that is `busy` or not, a draft or files that make a message or
/// not, and wheeld offering voice mode's ops or not.
pub fn right_button(busy: bool, has_message: bool, voice_offered: bool) -> RightButton {
    match (busy, has_message, voice_offered) {
        (true, _, _) => RightButton::Stop,
        (false, true, _) => RightButton::Send,
        (false, false, true) => RightButton::Voice,
        (false, false, false) => RightButton::Idle,
    }
}

/// The message a draft and its attachments' paths make (`composerMessage`): the text, then each
/// path in backticks on its own line, since a path may hold a space and the backticks keep it one
/// path. Empty when both are.
pub fn message(typed: &str, paths: &[String]) -> String {
    let listed = paths.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join("\n");
    [typed.trim(), listed.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// The draft with a message quoted at its top (`attachAsContext`): each line of the Markdown after
/// `> ` (a blank one as `>`), a blank line, then the draft as it was.
pub fn attach_as_context(draft: &str, markdown: &str) -> String {
    let quoted = markdown.split('\n').map(|l| if l.is_empty() { ">".to_owned() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n");
    format!("{quoted}\n\n{draft}")
}

/// What the composer's + menu offers (the phone's `AttachMenu`, design §8.6 K1): the file
/// picker and starting the conversation over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlusAction {
    AddFiles,
    Clear,
}

impl PlusAction {
    pub fn id(self) -> &'static str {
        match self {
            PlusAction::AddFiles => "add-files",
            PlusAction::Clear => "clear",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            PlusAction::AddFiles => "Add files…",
            PlusAction::Clear => "Clear chat",
        }
    }
}

/// The + menu's items, Clear chat only for a harness that starts over on `/clear` (`can_clear`).
pub fn plus_items(can_clear: bool) -> Vec<PlusAction> {
    [PlusAction::AddFiles, PlusAction::Clear].into_iter().filter(|a| can_clear || *a != PlusAction::Clear).collect()
}

/// Whether `/clear` starts the harness's conversation over (`AgentPanes.canClear`): Claude Code
/// resets on it; Codex and Pi take it as an ordinary message.
pub fn can_clear(harness: Option<&str>) -> bool {
    harness == Some("claude")
}

/// One file a composer holds for its next message: what its chip shows and the path that goes
/// out at send.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub id: u64,
    pub name: String,
    /// The size, or "Folder".
    pub detail: String,
    pub path: PathBuf,
    /// A PNG of the image at most 96 px on its longer side, made once when attached; None draws
    /// the document symbol (not an image, or one that does not decode).
    pub thumbnail: Option<Vec<u8>>,
    /// Why it could not be attached; a chip with one holds the message back until it is removed.
    pub failed: Option<String>,
    /// A copy the tray wrote (a pasted image), deleted with its folder when the chip goes.
    owned: bool,
    /// Where wheeld stored the file when the agent runs on another machine: the path the message
    /// carries, since `path` is only this Mac's.
    stored: Option<String>,
    /// The size or "Folder", which `detail` shows again once an upload ends.
    size: String,
    /// The file is on its way to the agent's machine.
    pub uploading: bool,
}

/// The files one agent's composer holds (`ComposerAttachments`). The agent runs on this Mac, so
/// a file is attached where it is and nothing is copied; an image with no file (a screenshot on
/// the clipboard) is written once as PNG to a folder of its own so it has a path to send.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tray {
    items: Vec<Attachment>,
    next: u64,
}

/// Where a pasted image is written: one folder per image under the temp dir's `wheel-attachments`.
pub fn attachments_folder() -> PathBuf {
    std::env::temp_dir().join("wheel-attachments")
}

/// Send the file at `path` to the wheeld `endpoint` reaches, at `target` (`/uploads/<pane>/<name>`),
/// and return the path wheeld stored it at, the one an agent there can read. A folder, a file over
/// the limit or an answer other than success is an `Err` saying why. Blocks, so it runs off the
/// window's thread.
pub fn upload(endpoint: &crate::daemon::Endpoint, path: &Path, target: String) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        return Err("a folder cannot go to another machine".into());
    }
    if meta.len() > wheel_proto::UPLOAD_MAX_BYTES {
        return Err(format!("over {} MB", wheel_proto::UPLOAD_MAX_BYTES >> 20));
    }
    let body = std::fs::read(path).map_err(|e| e.to_string())?;
    let reply = endpoint.put(wheel_proto::fetch::Put { target, if_match: None, body })?;
    if !(200..300).contains(&reply.status) {
        return Err(reply.error());
    }
    serde_json::from_slice::<serde_json::Value>(&reply.body)
        .ok()
        .and_then(|v| v["path"].as_str().map(str::to_owned))
        .ok_or_else(|| "wheeld stored the file but named no path".to_owned())
}

/// The extensions a chip draws as a thumbnail.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "heic", "tif", "tiff", "bmp"];

impl Tray {
    pub fn items(&self) -> &[Attachment] {
        &self.items
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    /// Each chip's path as the agent reads it: where wheeld stored it, else where it is here.
    pub fn paths(&self) -> Vec<String> {
        self.items.iter().map(|i| i.stored.clone().unwrap_or_else(|| i.path.to_string_lossy().into_owned())).collect()
    }
    /// Whether every chip can go out: none failed.
    pub fn ready(&self) -> bool {
        self.items.iter().all(|i| i.failed.is_none())
    }
    /// Whether a chip's file is still on its way to the agent's machine.
    pub fn uploading(&self) -> bool {
        self.items.iter().any(|i| i.uploading)
    }
    /// The chips whose files still have to reach the agent's machine: not yet stored there, not
    /// failed and not on their way.
    pub fn unsent(&self) -> Vec<(u64, PathBuf, String)> {
        self.items.iter().filter(|i| i.stored.is_none() && i.failed.is_none() && !i.uploading).map(|i| (i.id, i.path.clone(), i.name.clone())).collect()
    }
    /// Chip `id`'s file is on its way to the agent's machine.
    pub fn upload_started(&mut self, id: u64) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.uploading = true;
            i.detail = "Uploading…".into();
        }
    }
    /// Chip `id`'s file is stored at `path` on the agent's machine.
    pub fn upload_done(&mut self, id: u64, path: String) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.uploading = false;
            i.detail = i.size.clone();
            i.stored = Some(path);
        }
    }
    /// Chip `id`'s file could not reach the agent's machine, for `why`; the chip holds the message
    /// back until it is removed.
    pub fn upload_failed(&mut self, id: u64, why: String) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.uploading = false;
            i.detail = i.size.clone();
            i.failed = Some(why);
        }
    }

    fn push(&mut self, name: String, detail: String, path: PathBuf, thumbnail: Option<Vec<u8>>, failed: Option<String>, owned: bool) {
        self.next += 1;
        self.items.push(Attachment { id: self.next, name, size: detail.clone(), detail, path, thumbnail, failed, owned, stored: None, uploading: false });
    }

    /// Attach the file or folder at `path` where it is: its name, and its size or "Folder".
    pub fn add_file(&mut self, path: &Path) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned());
        let meta = std::fs::metadata(path).ok();
        let detail = match &meta {
            Some(m) if m.is_dir() => "Folder".to_owned(),
            Some(m) => byte_count(m.len()),
            None => String::new(),
        };
        let image = meta.as_ref().is_some_and(|m| m.is_file())
            && path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_lowercase().as_str()));
        let thumbnail = image.then(|| image::open(path).ok().and_then(|i| thumbnail(&i))).flatten();
        self.push(name, detail, path.to_owned(), thumbnail, None, false);
    }

    /// Attach image bytes that have no file: decoded, written as `Image-<stamp>.png` in a new
    /// folder under `folder`, and owned, so removing the chip deletes the folder. Bytes that do
    /// not decode or cannot be written leave a failed chip saying why.
    pub fn add_image(&mut self, bytes: &[u8], folder: &Path, stamp: &str) {
        let name = format!("Image-{stamp}.png");
        let dir = folder.join(uuid::Uuid::new_v4().to_string().to_uppercase());
        let file = dir.join(&name);
        let written = (|| -> Result<(u64, Option<Vec<u8>>), String> {
            let decoded = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            decoded.save_with_format(&file, image::ImageFormat::Png).map_err(|e| e.to_string())?;
            Ok((std::fs::metadata(&file).map(|m| m.len()).map_err(|e| e.to_string())?, thumbnail(&decoded)))
        })();
        match written {
            Ok((len, thumb)) => self.push(name, byte_count(len), file, thumb, None, true),
            Err(why) => {
                let _ = std::fs::remove_dir_all(&dir);
                self.push(name, String::new(), file, None, Some(format!("cannot save it: {why}")), false);
            }
        }
    }

    /// Take chip `id` out; a copy the tray wrote goes with its folder.
    pub fn remove(&mut self, id: u64) {
        let Some(at) = self.items.iter().position(|i| i.id == id) else { return };
        let item = self.items.remove(at);
        if item.owned && let Some(dir) = item.path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Empty the tray once its paths went out; the files stay where they are for the agent.
    pub fn sent(&mut self) {
        self.items.clear();
    }
}

/// A chip's thumbnail: the image scaled to at most 96 px on its longer side, as PNG.
fn thumbnail(image: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut png = vec![];
    image.thumbnail(192, 192).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

/// A size as Finder writes it (`ByteCountFormatter`'s file style, powers of 1000): bytes, whole
/// KB, then MB with one decimal and GB with two.
/// A size that rounds up to the next unit is written in that unit ("1.0 MB", never "1000 KB").
pub fn byte_count(n: u64) -> String {
    let (kb, mb) = ((n as f64 / 1e3).round(), (n as f64 / 1e6 * 10.).round() / 10.);
    match n {
        0 => "Zero KB".into(),
        1 => "1 byte".into(),
        n if n < 1000 => format!("{n} bytes"),
        _ if kb < 1000. => format!("{kb} KB"),
        _ if mb < 1000. => format!("{mb:.1} MB"),
        n => format!("{:.2} GB", n as f64 / 1e9),
    }
}

/// The local time as a pasted image's name carries it: `yyyyMMdd-HHmmss`.
pub fn stamp_now() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as libc::time_t).unwrap_or(0);
    // SAFETY: localtime_r writes only into `tm`, which outlives the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm) };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
}

/// One `chat.snippets` entry: a button above the composer that inserts `text` at the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Snippet {
    pub label: String,
    pub text: String,
}

/// What a space's settings put around its agents' composers: `chat.composer.placeholder`,
/// `chat.composer.hint` and `chat.snippets`. Empty draws nothing and reserves no room.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub placeholder: String,
    pub hint: String,
    pub snippets: Vec<Snippet>,
}

impl Look {
    /// Take one setting; false for a key that is not the composer's.
    pub fn apply(&mut self, key: &str, value: &str) -> bool {
        match key {
            "chat.composer.placeholder" => self.placeholder = value.to_owned(),
            "chat.composer.hint" => self.hint = value.to_owned(),
            "chat.snippets" => self.snippets = snippets(value),
            _ => return false,
        }
        true
    }
}

/// The composer's placeholder (HANDOFF.md §4.6): the space's `chat.composer.placeholder` when it
/// sets one, else "Queue for after this turn…" while the agent is `busy`, else "Reply to
/// <session> or hold ⌥ to talk", naming the `key` held to talk where there is one (the phone
/// holds the round button).
pub fn placeholder(set: &str, session: &str, busy: bool, key: Option<&str>) -> String {
    if !set.is_empty() {
        set.to_owned()
    } else if busy {
        "Queue for after this turn…".to_owned()
    } else {
        match key {
            Some(key) => format!("Reply to {session} or hold {key} to talk"),
            None => format!("Reply to {session} or hold to talk"),
        }
    }
}

/// How long ⌥ is held alone before it starts dictation, so ⌥ as a typing modifier never does.
pub const TALK_HOLD_MS: u64 = 300;

/// Holding ⌥ alone in an agent's composer to talk (HANDOFF.md §7.3): held `TALK_HOLD_MS` with
/// no key pressed, it starts dictating into that agent's draft; let go, it stops and the words go
/// into the draft. A key pressed before then means ⌥ was a typing modifier and talks nothing.
#[derive(Debug, Default)]
pub struct TalkHold {
    state: HoldState,
    next: u64,
}

#[derive(Debug, Default)]
enum HoldState {
    #[default]
    Idle,
    /// ⌥ is down alone and timer `id` runs for this agent.
    Armed(String, u64),
    Talking(String),
    /// ⌥ is still down but served as a typing modifier; nothing talks until it is let go.
    Spent,
}

/// What a step of `TalkHold` asks the client to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Hold {
    /// Start the hold timer with this id; `fired` takes it.
    Arm(u64),
    /// Start dictating into this agent's draft.
    Start(String),
    /// Stop dictating into this agent's draft.
    Stop(String),
    Nothing,
}

impl TalkHold {
    /// The modifiers changed: `option` is ⌥ down, `alone` is ⌥ down with no other modifier,
    /// `agent` the agent whose composer has the keyboard.
    pub fn modifiers(&mut self, option: bool, alone: bool, agent: Option<&str>) -> Hold {
        let after = if option { HoldState::Spent } else { HoldState::Idle };
        match (std::mem::take(&mut self.state), alone, agent) {
            (HoldState::Idle, true, Some(agent)) => {
                self.next += 1;
                self.state = HoldState::Armed(agent.to_owned(), self.next);
                Hold::Arm(self.next)
            }
            (HoldState::Talking(agent), false, _) => {
                self.state = after;
                Hold::Stop(agent)
            }
            (HoldState::Armed(..), false, _) => {
                self.state = after;
                Hold::Nothing
            }
            (HoldState::Spent, _, _) if option => {
                self.state = HoldState::Spent;
                Hold::Nothing
            }
            (state @ (HoldState::Armed(..) | HoldState::Talking(_)), true, _) => {
                self.state = state;
                Hold::Nothing
            }
            _ => Hold::Nothing,
        }
    }
    /// A key went down: before talking starts, ⌥ was a typing modifier.
    pub fn key(&mut self) {
        if matches!(self.state, HoldState::Armed(..)) {
            self.state = HoldState::Spent;
        }
    }
    /// Hold timer `id` ran out.
    pub fn fired(&mut self, id: u64) -> Hold {
        match &self.state {
            HoldState::Armed(agent, n) if *n == id => {
                let agent = agent.clone();
                self.state = HoldState::Talking(agent.clone());
                Hold::Start(agent)
            }
            _ => Hold::Nothing,
        }
    }
}

/// The entries of a `chat.snippets` value, which wheeld has already checked; anything else is none.
pub fn snippets(value: &str) -> Vec<Snippet> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str(value) else { return Vec::new() };
    items.iter().filter_map(|i| Some(Snippet { label: i.get("label")?.as_str()?.to_owned(), text: i.get("text")?.as_str()?.to_owned() })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holding_option_alone_talks_until_it_is_let_go() {
        let mut hold = TalkHold::default();
        assert_eq!(hold.modifiers(true, true, Some("a1")), Hold::Arm(1));
        assert_eq!(hold.fired(1), Hold::Start("a1".into()));
        hold.key();
        assert_eq!(hold.modifiers(false, false, Some("a1")), Hold::Stop("a1".into()), "a key while talking does not end it");
        // Option as a typing modifier: a key before the timer, so the timer starts nothing.
        assert_eq!(hold.modifiers(true, true, Some("a1")), Hold::Arm(2));
        hold.key();
        assert_eq!(hold.fired(2), Hold::Nothing);
        assert_eq!(hold.modifiers(false, false, Some("a1")), Hold::Nothing);
        // Let go before the timer: the old timer starts nothing.
        assert_eq!(hold.modifiers(true, true, Some("a1")), Hold::Arm(3));
        assert_eq!(hold.modifiers(false, false, Some("a1")), Hold::Nothing);
        assert_eq!(hold.fired(3), Hold::Nothing);
        assert_eq!(hold.modifiers(true, true, None), Hold::Nothing, "no composer has the keyboard");
        assert_eq!(hold.modifiers(false, false, None), Hold::Nothing);
    }

    #[test]
    fn option_used_in_a_chord_talks_nothing_until_it_is_let_go() {
        let mut hold = TalkHold::default();
        // ⌥, ⇧ down, K, ⇧ up: ⌥ is alone again but was a typing modifier.
        assert_eq!(hold.modifiers(true, true, Some("a1")), Hold::Arm(1));
        assert_eq!(hold.modifiers(true, false, Some("a1")), Hold::Nothing);
        hold.key();
        assert_eq!(hold.modifiers(true, true, Some("a1")), Hold::Nothing);
        assert_eq!(hold.fired(1), Hold::Nothing);
        // ⌥, K, ⇧ tapped: still nothing while ⌥ stays down.
        assert_eq!(hold.modifiers(false, false, Some("a1")), Hold::Nothing);
        assert_eq!(hold.modifiers(true, true, Some("a1")), Hold::Arm(2));
        hold.key();
        assert_eq!(hold.modifiers(true, false, Some("a1")), Hold::Nothing);
        assert_eq!(hold.modifiers(true, true, Some("a1")), Hold::Nothing);
        // Let go, then a clean hold talks.
        assert_eq!(hold.modifiers(false, false, Some("a1")), Hold::Nothing);
        assert_eq!(hold.modifiers(true, true, Some("a1")), Hold::Arm(3));
        assert_eq!(hold.fired(3), Hold::Start("a1".into()));
    }

    #[test]
    fn the_placeholder_names_the_session_until_a_turn_runs() {
        assert_eq!(placeholder("", "ios-redesign", false, Some("⌥")), "Reply to ios-redesign or hold ⌥ to talk");
        assert_eq!(placeholder("", "ios-redesign", false, None), "Reply to ios-redesign or hold to talk");
        assert_eq!(placeholder("", "ios-redesign", true, Some("⌥")), "Queue for after this turn…");
        assert_eq!(placeholder("Ask away", "ios-redesign", true, None), "Ask away", "the space's setting wins");
    }

    #[test]
    fn a_look_takes_the_composer_keys_and_only_those() {
        let mut look = Look::default();
        assert!(look.apply("chat.snippets", r#"[{"label":"Review","text":"Review the diff."},{"label":"x"}]"#));
        assert!(look.apply("chat.composer.hint", "Be brief."));
        assert!(!look.apply("chat.links.color", "text"));
        assert_eq!(look.snippets, vec![Snippet { label: "Review".into(), text: "Review the diff.".into() }]);
        assert_eq!(look.hint, "Be brief.");
        assert!(snippets("not json").is_empty());
    }

    #[test]
    fn the_right_button_stops_a_turn_sends_a_draft_and_otherwise_opens_voice() {
        assert_eq!(right_button(true, true, true), RightButton::Stop);
        assert_eq!(right_button(true, false, false), RightButton::Stop);
        assert_eq!(right_button(false, true, true), RightButton::Send);
        assert_eq!(right_button(false, false, true), RightButton::Voice);
        assert_eq!(right_button(false, false, false), RightButton::Idle);
    }

    #[test]
    fn attaching_a_message_quotes_it_above_the_draft() {
        assert_eq!(attach_as_context("", "one\n\ntwo"), "> one\n>\n> two\n\n");
        assert_eq!(attach_as_context("my words", "**yes**"), "> **yes**\n\nmy words");
    }

    #[test]
    fn the_plus_menu_offers_clear_chat_only_where_clear_starts_over() {
        assert!(can_clear(Some("claude")) && !can_clear(Some("codex")) && !can_clear(None));
        assert_eq!(plus_items(true), [PlusAction::AddFiles, PlusAction::Clear]);
        assert_eq!(plus_items(false), [PlusAction::AddFiles]);
    }

    fn commands(names: &[&str]) -> Vec<Command> {
        names.iter().map(|n| Command { name: (*n).into(), description: String::new() }).collect()
    }

    fn names(list: &[Command]) -> Vec<&str> {
        list.iter().map(|c| c.name.as_str()).collect()
    }

    #[test]
    fn the_prefix_opens_the_list_until_a_space_ends_the_name() {
        assert_eq!(query("/", '/'), Some(""));
        assert_eq!(query("/co", '/'), Some("co"));
        assert_eq!(query("/compact now", '/'), None);
        assert_eq!(query("hello", '/'), None);
        assert_eq!(query("run the /co", '/'), Some("co"));
        assert_eq!(query("run\n/", '/'), Some(""));
        assert_eq!(query("run the /compact ", '/'), None);
        assert_eq!(query("a/b", '/'), None, "a slash inside a word opens nothing");
        assert_eq!(prefix("claude"), Some('/'));
        assert_eq!(prefix("codex"), Some('$'));
        assert_eq!(prefix("pi"), None);
    }

    #[test]
    fn ranking_puts_a_prefix_first_then_containment_then_in_order_letters_then_descriptions() {
        let mut list = commands(&["review", "compact", "clear", "recompile", "cxt"]);
        list.push(Command { name: "zz".into(), description: "compact the context".into() });
        assert_eq!(names(&rank("", &list)), ["clear", "compact", "cxt", "recompile", "review", "zz"]);
        assert_eq!(names(&rank("comp", &list)), ["compact", "recompile", "zz"]);
        assert_eq!(names(&rank("ct", &list)), ["compact", "cxt", "zz"]);
        assert_eq!(names(&rank("CL", &list)), ["clear", "recompile"], "case is ignored, and c…l in order matches");
        assert!(rank("q", &list).is_empty());
    }

    #[test]
    fn claude_offers_the_commands_its_session_accepts_described_from_its_skills() {
        let skills = vec![SkillInfo { name: "review".into(), description: "Review the diff".into() }, SkillInfo { name: "deploy".into(), description: "ship".into() }];
        let said = vec!["review".to_owned(), "clear".to_owned(), "compact".to_owned()];
        let offered_claude = offered("claude", &skills, Some(&said));
        assert_eq!(names(&offered_claude), ["clear", "compact", "review"]);
        assert_eq!(offered_claude[2].description, "Review the diff");
        assert!(offered("claude", &skills, None).is_empty(), "nothing until the session says what it accepts");
        assert_eq!(names(&offered("codex", &skills, None)), ["review", "deploy"]);
    }

    #[test]
    fn arrows_choose_and_any_edit_starts_over() {
        let list = commands(&["clear", "compact", "review"]);
        let mut p = Picker::default();
        assert_eq!(p.matches("/", Some('/'), &list).len(), 3);
        assert!(!p.chosen());
        p.step(3, true);
        assert_eq!((p.highlighted(3), p.chosen()), (1, true));
        p.step(3, false);
        p.step(3, false);
        assert_eq!(p.highlighted(3), 2, "Up wraps to the last row");
        assert_eq!(p.highlighted(1), 0, "a shorter list keeps the highlight on a row");
        p.edited();
        assert_eq!((p.highlighted(3), p.chosen()), (0, false), "a typed letter, even one erased again, starts the highlight over");
        p.dismiss("/c");
        assert!(p.matches("/c", Some('/'), &list).is_empty());
        assert_eq!(p.matches("/co", Some('/'), &list).len(), 1, "a changed draft opens the list again");
        assert!(p.matches("/", None, &list).is_empty(), "a harness with no prefix opens no list");
        assert_eq!(accepted("/co", '/', &list[1]), "/compact ");
        assert_eq!(accepted("run the /co", '/', &list[1]), "run the /compact ");
    }

    #[test]
    fn take_back_picks_the_unanswered_turn_or_the_last_queued_one_while_idle() {
        assert_eq!(take_back_target(Some(4), true, &[5, 6]), Some(4));
        assert_eq!(take_back_target(None, true, &[5, 6]), None, "a running turn that answered keeps its queue");
        assert_eq!(take_back_target(None, false, &[5, 6]), Some(6));
        assert_eq!(take_back_target(None, false, &[]), None);
        assert_eq!(restored("", "fix it"), "fix it");
        assert_eq!(restored("also", "fix it"), "also\nfix it");
    }

    #[test]
    fn a_message_puts_each_path_in_backticks_on_its_own_line_after_the_text() {
        let paths = vec!["/tmp/a b.txt".to_owned(), "/tmp/dir".to_owned()];
        assert_eq!(message("  look at these \n", &paths), "look at these\n\n`/tmp/a b.txt`\n`/tmp/dir`");
        assert_eq!(message("", &paths), "`/tmp/a b.txt`\n`/tmp/dir`", "attachments alone make a message");
        assert_eq!(message(" hi ", &[]), "hi");
        assert_eq!(message("  ", &[]), "");
    }

    #[test]
    fn an_uploaded_chip_sends_the_path_wheeld_stored_and_holds_the_message_until_it_lands() {
        let root = std::env::temp_dir().join(format!("wheel-tray-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), b"a").unwrap();
        std::fs::write(root.join("b.txt"), b"b").unwrap();
        let mut tray = Tray::default();
        tray.add_file(&root.join("a.txt"));
        tray.add_file(&root.join("b.txt"));
        let (a, b) = (tray.items()[0].id, tray.items()[1].id);
        assert_eq!(tray.unsent().iter().map(|u| u.2.as_str()).collect::<Vec<_>>(), ["a.txt", "b.txt"]);
        tray.upload_started(a);
        tray.upload_started(b);
        assert!(tray.uploading() && tray.unsent().is_empty());
        assert_eq!(tray.items()[0].detail, "Uploading…");
        tray.upload_done(a, "/srv/uploads/p1/a.txt".into());
        tray.upload_failed(b, "over 100 MB".into());
        assert!(!tray.uploading() && !tray.ready());
        assert_eq!((tray.items()[0].detail.as_str(), tray.items()[1].detail.as_str()), ("1 byte", "1 byte"));
        assert_eq!(tray.paths()[0], "/srv/uploads/p1/a.txt");
        tray.remove(a);
        assert!(root.join("a.txt").exists(), "removing a chip never deletes the file it named");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_tray_attaches_files_where_they_are_and_owns_only_pasted_images() {
        let root = std::env::temp_dir().join(format!("wheel-tray-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("dir")).unwrap();
        std::fs::write(root.join("notes.txt"), vec![b'x'; 1500]).unwrap();
        let mut tray = Tray::default();
        tray.add_file(&root.join("notes.txt"));
        tray.add_file(&root.join("dir"));
        assert_eq!(tray.items().iter().map(|i| (i.name.as_str(), i.detail.as_str(), i.thumbnail.is_some())).collect::<Vec<_>>(), [("notes.txt", "2 KB", false), ("dir", "Folder", false)]);

        let mut png = vec![];
        image::RgbaImage::from_pixel(4, 3, image::Rgba([200, 30, 30, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let pasted = root.join("pasted");
        tray.add_image(&png, &pasted, "20261112-073000");
        let shot = tray.items()[2].clone();
        assert_eq!((shot.name.as_str(), shot.thumbnail.is_some(), shot.failed.is_none()), ("Image-20261112-073000.png", true, true));
        std::fs::write(root.join("broken.png"), b"not a png").unwrap();
        tray.add_file(&root.join("broken.png"));
        assert!(tray.items()[3].thumbnail.is_none(), "an image file that does not decode draws the document symbol");
        tray.remove(tray.items()[3].id);
        assert!(shot.path.starts_with(&pasted) && shot.path.exists());
        assert_eq!(image::open(&shot.path).unwrap().width(), 4);
        assert!(tray.ready());

        tray.add_image(b"not an image", &pasted, "20261112-073001");
        assert!(tray.items()[3].failed.as_deref().is_some_and(|w| w.starts_with("cannot save it")));
        assert!(!tray.ready(), "a failed chip holds the message back");
        tray.remove(tray.items()[3].id);
        assert!(tray.ready());

        tray.remove(shot.id);
        assert!(!shot.path.parent().unwrap().exists(), "removing a pasted image deletes its folder");
        tray.remove(tray.items()[0].id);
        assert!(root.join("notes.txt").exists(), "removing a file's chip leaves the file");
        assert_eq!(tray.paths(), [root.join("dir").to_string_lossy().into_owned()]);
        tray.sent();
        assert!(tray.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sizes_read_as_finder_writes_them() {
        assert_eq!(byte_count(0), "Zero KB");
        assert_eq!(byte_count(1), "1 byte");
        assert_eq!(byte_count(512), "512 bytes");
        assert_eq!(byte_count(12_345), "12 KB");
        assert_eq!(byte_count(1_234_567), "1.2 MB");
        assert_eq!(byte_count(999_500), "1.0 MB", "a size that rounds to 1000 KB is written in MB");
        assert_eq!(byte_count(999_400), "999 KB");
        assert_eq!(byte_count(2_500_000_000), "2.50 GB");
        assert_eq!(stamp_now().len(), 15);
    }
}
