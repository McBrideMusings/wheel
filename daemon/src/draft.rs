//! Whether the person has something half typed in a terminal agent's composer, read from the keys
//! alone: wheeld cannot see inside the TUI, so whatever a key may have left there counts as a
//! draft until a key, or the turn it started, shows it gone. A held send
//! (`AppState::term_agent_send_held`) waits on this.

use std::time::{Duration, Instant};

/// How long after Return a turn's start still proves that Return sent the draft.
const STARTS_WITHIN: Duration = Duration::from_secs(3);
/// Return this soon after a burst of text can be read as part of a paste: a newline, not a send.
const BURST: Duration = Duration::from_millis(150);
/// Two characters closer than this were not typed by hand.
const BY_HAND: Duration = Duration::from_millis(10);

/// What the terminal's agent was doing as the keys arrived.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Doing {
    /// It reported idle.
    Idle,
    Working,
    /// It waits on the person: keys answer its prompt, and the composer behind it stays as it was.
    Asking,
    /// Its hooks have said nothing.
    #[default]
    Unknown,
}

pub(crate) struct Scene<'a> {
    pub doing: Doing,
    pub cols: u16,
    /// Codex refuses Return in some states of a running turn, and Tab sends.
    pub codex: &'a dyn Fn() -> bool,
    /// The shell itself reads the keys, so no agent's composer does.
    pub shell: &'a dyn Fn() -> bool,
}

/// Why Return alone does not show the draft gone, the greater winning.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
enum Doubt {
    #[default]
    None,
    /// A key opened a menu or brought back an old message, so Return may pick instead of send.
    Menu,
    /// Claude Code's stash: the draft comes back once the next message is sent.
    Stashed,
    /// An editor may be open, where neither Return nor Ctrl-C says anything about the composer.
    Editor,
}

/// Commands every agent runs at once from their full name, starting no turn.
const RUN_AT_ONCE: [&[u8]; 3] = [b"/clear", b"/compact", b"/new"];
/// More typed text than this is not kept.
const TEXT_MAX: usize = 4096;

// No Debug: it holds what the person typed.
#[derive(Default)]
pub(crate) struct Draft {
    held: bool,
    doubt: Doubt,
    /// The agent was stopped with Ctrl-Z, its composer as it was, and the shell has the keys.
    suspended: bool,
    /// The draft was there before the prompt the agent now shows.
    behind_prompt: bool,
    /// What the composer holds, while only typing and Backspace have touched it.
    text: Option<Vec<u8>>,
    /// Return picks from a completion list (`@file`, `$skill`, a path after Tab), or may.
    completing: bool,
    /// The draft holds something that deleting back to makes `completing` again.
    marked: bool,
    /// The draft is a `/command`, whose arguments may complete too.
    command: bool,
    after_space: bool,
    backslash: bool,
    pasting: bool,
    /// The start of a paste's end marker, cut off by the end of a message.
    cut: Vec<u8>,
    returned: Option<Instant>,
    burst: Option<Instant>,
    typed: Option<Instant>,
    interrupted: bool,
    answered: bool,
}

#[derive(Debug, PartialEq)]
enum Key {
    Text(u8),
    PasteStart,
    Return,
    /// A newline inside the message.
    Newline,
    Tab,
    Backspace,
    KillWord,
    /// Deletes back to the start of the line.
    KillLine,
    Interrupt,
    /// Moves or deletes, and can put nothing in an empty composer.
    Edit,
    /// Can put text in an empty composer, and Return still sends it.
    Insert,
    /// Up and Down: a choice in a prompt, an old message in the composer.
    Recall,
    /// Opens or closes a view over the composer, where Return does something else.
    View,
    Stash,
    Suspend,
    Editor,
    Other,
}

const PASTE_END: &[u8] = b"\x1b[201~";

impl Draft {
    /// A draft may be there and nothing is known of it.
    pub(crate) fn unknown() -> Self {
        Draft { held: true, doubt: Doubt::Menu, ..Draft::default() }
    }

    pub(crate) fn held(&self) -> bool {
        self.held
    }

    fn clear(&mut self) {
        *self = Draft::default();
    }

    fn hold(&mut self) {
        self.held = true;
        self.text = None;
    }

    fn doubt(&mut self, doubt: Doubt) {
        self.hold();
        if doubt > self.doubt {
            self.doubt = doubt;
        }
    }

    /// Whether `bytes` hold anything the person typed, not only what a terminal says by itself.
    pub(crate) fn typing(&self, bytes: &[u8]) -> bool {
        self.pasting || !keys(bytes).0.is_empty()
    }

    /// Bytes a client sent to the terminal at `now`.
    pub(crate) fn take(&mut self, bytes: &[u8], now: Instant, scene: &Scene) {
        let mut rest = std::mem::take(&mut self.cut);
        rest.extend_from_slice(bytes);
        let mut rest = rest.as_slice();
        let mut text = 0;
        loop {
            if self.pasting {
                self.marked |= rest.iter().any(|b| b"@$\\".contains(b));
                let Some(end) = rest.windows(PASTE_END.len()).position(|w| w == PASTE_END) else {
                    let keep = (1..PASTE_END.len()).rev().find(|n| rest.ends_with(&PASTE_END[..*n])).unwrap_or(0);
                    self.cut = rest[rest.len() - keep..].to_vec();
                    if rest.len() > keep {
                        self.backslash = rest[rest.len() - keep - 1] == b'\\';
                    }
                    return;
                };
                if end > 0 {
                    self.backslash = rest[end - 1] == b'\\';
                }
                self.pasting = false;
                self.burst = Some(now);
                rest = &rest[end + PASTE_END.len()..];
            }
            let (found, used) = keys(rest);
            for key in &found {
                if matches!(key, Key::Text(_)) {
                    text += 1;
                    // One character is up to four bytes; more at once came from no keyboard.
                    let by_hand = self.typed.is_none_or(|t| now == t || now.duration_since(t) >= BY_HAND);
                    if text > 4 || !by_hand {
                        self.burst = Some(now);
                    }
                }
                self.press(key, text > 0, now, scene);
            }
            if text > 0 {
                self.typed = Some(now);
            }
            if !self.pasting {
                return;
            }
            rest = &rest[used..];
        }
    }

    fn press(&mut self, key: &Key, with_text: bool, now: Instant, scene: &Scene) {
        if scene.doing != Doing::Asking {
            (self.answered, self.behind_prompt) = (false, false);
        } else {
            match key {
                Key::Return if self.behind_prompt || !self.held => return,
                Key::Recall => return,
                // Whether the prompt or the composer took it is not known.
                Key::Edit | Key::Backspace | Key::KillWord | Key::KillLine => {
                    self.text = None;
                    return;
                }
                // One letter or digit picks an answer; what follows it is typed.
                Key::Text(_) if !self.held && !std::mem::replace(&mut self.answered, true) => return,
                _ => {}
            }
        }
        let interrupted = std::mem::take(&mut self.interrupted);
        if *key != Key::Return {
            self.returned = None;
        }
        let backslash = std::mem::take(&mut self.backslash);
        // After any key but text, the cursor may stand at the start of a word.
        let word_starts = std::mem::replace(&mut self.after_space, true);
        match key {
            Key::Text(byte) => {
                let starts = !self.held;
                if starts {
                    self.held = true;
                    self.text = Some(Vec::new());
                    self.command = *byte == b'/';
                }
                match byte {
                    b' ' => self.completing = false,
                    b'@' | b'$' if starts || word_starts => (self.completing, self.marked) = (true, true),
                    b'/' if word_starts && self.text.is_none() => (self.completing, self.marked) = (true, true),
                    b'\\' => self.marked = true,
                    _ => {}
                }
                match &mut self.text {
                    Some(text) if text.len() < TEXT_MAX => text.push(*byte),
                    _ => self.text = None,
                }
                self.after_space = *byte == b' ';
                self.backslash = *byte == b'\\';
            }
            Key::PasteStart => {
                self.hold();
                self.pasting = true;
            }
            Key::Newline => self.newline(),
            Key::Insert => self.hold(),
            Key::Tab => {
                self.hold();
                self.completing = true;
                self.returned = (scene.codex)().then_some(now);
            }
            Key::Edit => {
                self.text = None;
                self.completing |= self.marked;
            }
            Key::Backspace => {
                self.completing |= self.marked;
                if let Some(text) = &mut self.text {
                    // A character is its first byte and the UTF-8 continuation bytes after it.
                    while text.pop().is_some_and(|b| b & 0xc0 == 0x80) {}
                    if text.is_empty() && self.doubt == Doubt::None {
                        self.clear();
                    }
                }
            }
            // One plain word, or short enough to be one line on the screen: all of it, whichever
            // kind of word or line the agent deletes.
            Key::KillWord | Key::KillLine => match &self.text {
                Some(text)
                    if self.doubt == Doubt::None
                        && match key {
                            Key::KillWord => text.iter().all(u8::is_ascii_alphanumeric),
                            _ => text.len() * 2 + 8 < usize::from(scene.cols),
                        } =>
                {
                    self.clear()
                }
                _ => {
                    self.text = None;
                    self.completing |= self.marked;
                }
            },
            Key::View if !self.held => {}
            Key::Suspend => self.suspended |= self.held && !(scene.shell)(),
            Key::Interrupt => {
                // Stopping a turn can put its message back in the composer.
                if scene.doing != Doing::Idle {
                    self.doubt(Doubt::Menu);
                } else if self.doubt == Doubt::None && !self.completing {
                    self.clear();
                } else if self.doubt > Doubt::Menu {
                } else if interrupted {
                    // The first closed the menu, the second emptied the composer.
                    self.clear();
                } else {
                    self.interrupted = true;
                }
            }
            Key::Recall | Key::View | Key::Other => self.doubt(Doubt::Menu),
            Key::Stash => self.doubt(Doubt::Stashed),
            Key::Editor => self.doubt(Doubt::Editor),
            Key::Return => self.press_return(backslash, with_text, now, scene),
        }
    }

    fn newline(&mut self) {
        self.hold();
        self.completing = false;
    }

    fn press_return(&mut self, backslash: bool, with_text: bool, now: Instant, scene: &Scene) {
        if (scene.shell)() {
            if !self.suspended {
                self.clear();
            }
            return;
        }
        if !self.held {
            return;
        }
        self.returned = Some(now);
        let runs = self.doubt == Doubt::None && self.text.as_ref().is_some_and(|t| RUN_AT_ONCE.contains(&t.as_slice()));
        if (self.completing || self.command) && !runs {
            self.doubt(Doubt::Menu);
            self.completing = false;
        } else if self.doubt != Doubt::None || self.suspended || (scene.doing == Doing::Working && (scene.codex)()) {
            self.text = None;
        } else if backslash || with_text || self.burst.is_some_and(|b| now.duration_since(b) < BURST) {
            self.newline();
        } else {
            self.clear();
        }
    }

    /// The agent's hooks reported a turn's start: Return, with nothing typed since, sent the draft.
    pub(crate) fn turn_started(&mut self, now: Instant) {
        if self.returned.is_some_and(|r| now.duration_since(r) < STARTS_WITHIN) {
            let stashed = self.doubt == Doubt::Stashed;
            self.clear();
            if stashed {
                self.doubt(Doubt::Menu);
            }
        }
    }

    /// The agent's hooks reported a prompt for the person, a new one each time.
    pub(crate) fn prompted(&mut self) {
        self.answered = false;
        self.behind_prompt = self.held;
    }

    /// A message was pasted behind the draft and submitted, so the draft went with it.
    pub(crate) fn submitted(&mut self) {
        if self.doubt == Doubt::None && !self.suspended {
            self.clear();
        }
    }
}

/// The keys in `bytes`, up to and with the start of a paste, and how many bytes they took. What a
/// terminal says by itself (its replies, focus, the mouse, a key let go) is no key.
fn keys(bytes: &[u8]) -> (Vec<Key>, usize) {
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != 0x1b {
            found.push(control(bytes[at]));
            at += 1;
            continue;
        }
        at += 1;
        let Some(&next) = bytes.get(at) else {
            found.push(Key::Other);
            break;
        };
        match next {
            b'[' => {
                let start = at + 1;
                let mut end = start;
                while bytes.get(end).is_some_and(|b| (0x20..0x40).contains(b)) {
                    end += 1;
                }
                let Some(&last) = bytes.get(end) else {
                    found.push(Key::Other);
                    return (found, bytes.len());
                };
                at = end + 1;
                let params = &bytes[start..end];
                // The old mouse report carries three more bytes.
                if last == b'M' && params.is_empty() {
                    at = (at + 3).min(bytes.len());
                    continue;
                }
                if last == b'~' && params == b"200" {
                    found.push(Key::PasteStart);
                    return (found, at);
                }
                found.extend(sequence(params, last));
            }
            // OSC, DCS, APC, PM and SOS run to BEL or `ESC \`.
            b']' | b'P' | b'_' | b'^' | b'X' => {
                while at < bytes.len() && bytes[at] != 0x07 && !bytes[at..].starts_with(b"\x1b\\") {
                    at += 1;
                }
                at = (at + if bytes.get(at) == Some(&0x07) { 1 } else { 2 }).min(bytes.len());
            }
            b'O' => {
                match bytes.get(at + 1) {
                    Some(&last) => found.extend(sequence(b"1", last)),
                    None => found.push(Key::Other),
                }
                at = (at + 2).min(bytes.len());
            }
            0x1b => found.push(Key::Other),
            _ => {
                found.push(alt(next));
                at += 1;
            }
        }
    }
    (found, at)
}

fn control(byte: u8) -> Key {
    match byte {
        b'\r' => Key::Return,
        b'\n' => Key::Newline,
        b'\t' => Key::Tab,
        0x08 | 0x7f => Key::Backspace,
        0x03 => Key::Interrupt,
        0x15 => Key::KillLine,
        0x17 => Key::KillWord,
        // Ctrl-A, B, D, E, F, K and L.
        0x01 | 0x02 | 0x04 | 0x05 | 0x06 | 0x0b | 0x0c => Key::Edit,
        // Ctrl-O and Ctrl-T.
        0x0f | 0x14 => Key::View,
        0x13 => Key::Stash,
        0x1a => Key::Suspend,
        // Ctrl-Y puts back what was deleted.
        0x19 => Key::Insert,
        0x0e | 0x10 => Key::Recall,
        // Ctrl-G, and Ctrl-X as in Ctrl-X Ctrl-E.
        0x07 | 0x18 => Key::Editor,
        0x00..=0x1f => Key::Other,
        _ => Key::Text(byte),
    }
}

fn alt(byte: u8) -> Key {
    match byte {
        b'\r' | b'\n' => Key::Newline,
        b'b' | b'f' | b'd' => Key::Edit,
        0x08 | 0x7f => Key::KillWord,
        _ => Key::Other,
    }
}

/// The key of one CSI sequence, None when the terminal said it by itself.
fn sequence(params: &[u8], last: u8) -> Option<Key> {
    // Replies and the SGR mouse report start with a private mark.
    if params.first().is_some_and(|b| (b'<'..=b'?').contains(b)) {
        return None;
    }
    let text = String::from_utf8_lossy(params);
    let fields: Vec<Vec<u32>> =
        text.split(';').map(|f| f.split(':').map(|n| n.parse().unwrap_or(0)).collect()).collect();
    let field = |i: usize| fields.get(i).and_then(|f| f.first()).copied().unwrap_or(0);
    // `:3` after the modifiers: the key was let go.
    if fields.get(1).and_then(|f| f.get(1)) == Some(&3) {
        return None;
    }
    Some(match last {
        b'I' | b'O' if params.is_empty() => return None,
        b'R' | b'n' | b'c' | b't' | b'y' => return None,
        b'u' => return kitty(field(0), field(1)),
        b'~' if field(0) == 27 => return kitty(field(2), field(1)),
        // Home, Delete, End, Page Up and Page Down.
        b'~' if matches!(field(0), 1 | 3..=8) => Key::Edit,
        b'D' | b'H' | b'F' | b'Z' => Key::Edit,
        // Right takes the suggestion an empty composer shows.
        b'C' => Key::Insert,
        b'A' | b'B' => Key::Recall,
        b'M' => Key::Return,
        _ => Key::Other,
    })
}

/// A key as the kitty protocol and xterm's modifyOtherKeys number it.
fn kitty(code: u32, modifiers: u32) -> Option<Key> {
    // Bits: shift 1, alt 2, ctrl 4, super 8, hyper 16, meta 32; the locks above them change nothing.
    let held = modifiers.saturating_sub(1) & 0x3f;
    // Caps Lock, Scroll Lock, Num Lock, and the modifiers by themselves.
    if matches!(code, 57358..=57360 | 57441..=57454) {
        return None;
    }
    let byte = u8::try_from(code).ok();
    Some(match (code, held) {
        (13 | 57414, 0) => Key::Return,
        (13 | 57414, 1..=3) => Key::Newline,
        (9, 0) => Key::Tab,
        (9, 1) => Key::Edit,
        (8 | 127, 0 | 1) => Key::Backspace,
        (8 | 127, 2 | 4) => Key::KillWord,
        (_, 4 | 5) if byte.is_some_and(|b| b.is_ascii_alphabetic()) => control(code as u8 & 0x1f),
        (_, 2) if byte.is_some() => alt(code as u8),
        // As text it would be UTF-8; one byte stands for the character.
        (32.., 0 | 1) if code < 57344 => Key::Text(byte.filter(u8::is_ascii).unwrap_or(b'?')),
        _ => Key::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Desk {
        draft: Draft,
        now: Instant,
        doing: Doing,
        codex: bool,
        shell: bool,
    }

    impl Desk {
        fn new(doing: Doing) -> Desk {
            Desk { draft: Draft::default(), now: Instant::now(), doing, codex: false, shell: false }
        }

        /// Each message a second after the last; whether a send is held after them.
        fn sends(&mut self, messages: &[&[u8]]) -> bool {
            for bytes in messages {
                self.after(1000, bytes);
            }
            self.draft.held()
        }

        fn after(&mut self, ms: u64, bytes: &[u8]) -> bool {
            self.now += Duration::from_millis(ms);
            let (codex, shell) = (self.codex, self.shell);
            let scene = Scene { doing: self.doing, cols: 80, codex: &|| codex, shell: &|| shell };
            self.draft.take(bytes, self.now, &scene);
            self.draft.held()
        }

        fn starts_turn(&mut self, ms: u64) -> bool {
            self.draft.turn_started(self.now + Duration::from_millis(ms));
            self.draft.held()
        }
    }

    fn idle(messages: &[&[u8]]) -> bool {
        Desk::new(Doing::Idle).sends(messages)
    }

    #[test]
    fn what_a_terminal_says_by_itself_is_no_draft() {
        for report in [
            &b"\x1b[I"[..], b"\x1b[O", b"\x1b[<0;3;4M", b"\x1b[<35;80;24m", b"\x1b[M !!", b"\x1b[12;40R", b"\x1b[?62;22c",
            b"\x1b[>1;10;0c", b"\x1b[?1u", b"\x1b[0n", b"\x1b[?2026;2$y", b"\x1b[8;24;80t", b"\x1b]11;rgb:0000/0000/0000\x07",
            b"\x1b]10;rgb:ffff/ffff/ffff\x1b\\", b"\x1bP1$r0m\x1b\\", b"\x1b_Gi=1;OK\x1b\\", b"\x1b[97;1:3u", b"\x1b[57441;2u",
            b"\x1b[1;1:3A", b"",
        ] {
            assert!(!idle(&[report]), "{report:?}");
            assert!(!Draft::default().typing(report), "{report:?}");
            assert!(idle(&[b"h", report]), "{report:?} ends no draft");
        }
    }

    #[test]
    fn text_is_a_draft_until_return() {
        assert!(idle(&[b"h"]));
        assert!(idle(&[b"h", b"i"]));
        assert!(!idle(&[b"h", b"i", b"\r"]));
        assert!(idle(&[b"h", b"\r", b"x"]));
        assert!(idle(&[b"\x1b[104u"]) && !idle(&[b"\x1b[104u", b"\x1b[13u", b"\x1b[13;1:3u"]));
        assert!(!idle(&[b"\x1b[200~a\rb\x1b[201~", b"\r"]));
        // The end marker cut in two, and a Return inside the paste.
        assert!(!idle(&[b"\x1b[200~a\r", b"b\r\x1b[20", b"1~", b"\r"]));
        assert!(idle(&[b"\x1b[200~a", b"\r"]));
    }

    #[test]
    fn a_return_that_only_adds_a_line_sends_nothing() {
        for keys in [
            &[&b"a"[..], b"\x1b\r"][..],
            &[b"a", b"\x1b[13;2u"],
            &[b"a", b"\n"],
            &[b"a", b"\\", b"\r"],
            &[b"\x1b[200~a\\\x1b[201~", b"\r"],
            &[b"hello there\r"],
        ] {
            assert!(idle(keys), "{keys:?}");
            assert!(!idle(&[keys, &[b"b", b"\r"]].concat()), "{keys:?}, then a line that is sent");
        }
        let mut desk = Desk::new(Doing::Idle);
        desk.after(1000, b"hello there");
        assert!(desk.after(20, b"\r"), "text and Return this close read as a paste");
    }

    #[test]
    fn deleting_the_draft_ends_it() {
        assert!(idle(&[b"a", b"b", b"\x7f"]));
        assert!(!idle(&[b"a", b"b", b"\x7f", b"\x7f"]));
        assert!(!idle(&["é".as_bytes(), b"\x7f"]));
        assert!(!idle(&[b"abc", b"\x15"]));
        assert!(idle(&[&[b'a'; 60], b"\x15"]), "more than one line on the screen");
        assert!(idle(&[b"a", b"\n", b"b", b"\x15"]));
        assert!(!idle(&[b"abc", b"\x03"]) && !idle(&[b"abc", b"\x1b[99;5u"]));
        assert!(!idle(&[b"hello", b"\x17"]) && idle(&[b"a.b", b"\x17"]));
        assert!(!idle(&[b"\x7f", b"\x15", b"\x1b[D", b"\x1b[Z"]), "nothing to delete or move over");
        assert!(idle(&[b"ab", b"\x1b[D", b"\x7f", b"\x7f"]), "the cursor was moved");
    }

    #[test]
    fn a_menu_or_an_old_message_waits_for_a_turn_to_start() {
        // A file picked, a command picked, a rewind, history, a search in it.
        for keys in [
            &[&b"see "[..], b"@", b"re", b"\r"][..],
            &[b"/", b"mo", b"\r"],
            &[b"\x1b", b"\x1b", b"\x1b[A", b"\r", b"\r"],
            &[b"\x1b[A", b"\r"],
            &[b"\x12", b"old", b"\r"],
            &[b"\x16", b"look", b"\r"],
            &[b"/model son", b"\r"],
            &[b"see ./sr", b"\t", b"\r"],
            &[b"@re", b" ", b"\x7f", b"\r"],
            &[b"a\\x", b"\x7f", b"\r"],
            &[b"hello", b"\x0f", b"\r"],
        ] {
            let mut desk = Desk::new(Doing::Idle);
            assert!(desk.sends(keys), "{keys:?}");
            assert!(!desk.starts_turn(500), "{keys:?} started a turn");
            assert!(Desk::new(Doing::Idle).sends(&[keys, &[b"x"]].concat()));
        }
        let mut desk = Desk::new(Doing::Idle);
        desk.sends(&[b"\x1b[A", b"\r"]);
        assert!(desk.starts_turn(5000), "a turn that starts later is another's");
        let mut desk = Desk::new(Doing::Idle);
        desk.sends(&[b"\x1b[A", b"\r", b"x"]);
        assert!(desk.starts_turn(10), "typed since that Return");
        assert!(!idle(&[b"mail a@b.c", b"\r"]) && !idle(&[b"see @re now", b"\r"]));
    }

    #[test]
    fn what_puts_nothing_in_an_empty_composer_is_no_draft() {
        for keys in [&[&b"/clear"[..], b"\r"][..], &[b"/", b"n", b"ew", b"\r"], &[b"\x0f", b"\x0f"], &[b"\x14"]] {
            assert!(!idle(keys), "{keys:?}");
        }
    }

    #[test]
    fn a_stashed_draft_comes_back_after_the_next_message() {
        let mut desk = Desk::new(Doing::Idle);
        assert!(desk.sends(&[b"a long one", b"\x13", b"quick", b"\r"]) && desk.starts_turn(100));
        assert!(desk.sends(&[b"\r"]) && !desk.starts_turn(100), "then it is sent itself");
    }

    #[test]
    fn a_suspended_agent_keeps_its_draft() {
        let mut desk = Desk::new(Doing::Idle);
        desk.sends(&[b"half", b"\x1a"]);
        desk.shell = true;
        assert!(desk.sends(&[b"fg", b"\r"]));
        desk.shell = false;
        assert!(desk.sends(&[b"\r"]) && !desk.starts_turn(100));
    }

    #[test]
    fn ctrl_c_empties_an_idle_composer_only() {
        assert!(idle(&[b"\x1b[A", b"\x03"]) && !idle(&[b"\x1b[A", b"\x03", b"\x03"]));
        assert!(idle(&[b"\x07", b"\x03", b"\x03"]), "an editor is open");
        for doing in [Doing::Working, Doing::Unknown] {
            assert!(Desk::new(doing).sends(&[b"\x03"]), "the stopped turn's message may be back");
        }
    }

    #[test]
    fn answering_a_prompt_neither_sends_nor_starts_a_draft() {
        for keys in [&[&b"1"[..]][..], &[b"\r"], &[b"\x1b[B", b"\r"], &[b"3", b"use the other", b"\r"]] {
            let mut desk = Desk::new(Doing::Asking);
            assert!(!desk.sends(keys), "{keys:?}");
            desk.draft.prompted();
            assert!(!desk.sends(keys), "{keys:?} to a second prompt");
        }
        for keys in [&[&b"1"[..]][..], &[b"\r"], &[b"\x7f", b"\x7f", b"\x7f", b"\x7f"], &[b"\x15"]] {
            let mut desk = Desk::new(Doing::Working);
            desk.sends(&[b"half"]);
            desk.doing = Doing::Asking;
            desk.draft.prompted();
            assert!(desk.sends(keys), "{keys:?} left the draft behind the prompt");
        }
        assert!(Desk::new(Doing::Asking).sends(&[b"1", b"n"]), "typed after the answer");
    }

    #[test]
    fn codex_mid_turn_may_refuse_return() {
        let mut desk = Desk::new(Doing::Working);
        assert!(!desk.sends(&[b"a", b"\r"]));
        desk.codex = true;
        assert!(desk.sends(&[b"a", b"\r"]));
        let mut desk = Desk { codex: true, ..Desk::new(Doing::Idle) };
        assert!(desk.sends(&[b"a", b"\t"]) && !desk.starts_turn(100), "Tab sends in Codex");
    }

    #[test]
    fn the_shells_own_line_is_no_draft() {
        let mut desk = Desk { shell: true, ..Desk::new(Doing::Unknown) };
        assert!(!desk.sends(&[b"\x1b[A", b"\x12", b"cla", b"\t", b"\r"]));
        desk.shell = false;
        assert!(desk.sends(&[b"h"]), "typed while the agent starts");
    }

    #[test]
    fn a_restart_that_says_nothing_holds() {
        let mut desk = Desk { draft: Draft::unknown(), ..Desk::new(Doing::Idle) };
        assert!(desk.sends(&[b"hi", b"\r"]) && !desk.starts_turn(100));
    }
}
