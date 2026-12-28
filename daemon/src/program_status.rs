//! What a program in a terminal says it is doing, in band: OSC 7501, the Program Status Protocol
//! (<https://www.superlogical.com/rex/docs/build/program-status>), taken as written so a program
//! that reports to one terminal reports to Wheel too, over ssh included. OSC 9;4 progress maps to
//! the root record until the first OSC 7501 report, OSC 133 A (a new shell prompt) and the shell's
//! exit drop the records of a program that is no longer running, and `ESC c` (a full reset) drops
//! every record.

use std::collections::BTreeMap;

use base64::Engine;
use wheel_proto::PaneStatus;

/// The longest sequence the protocol allows, `OSC` through `ST`; a longer body is dropped whole.
const SEQUENCE_MAX: usize = 4096;
/// The body that fits: the sequence less `ESC ]` and a two-byte `ST`.
const BODY_MAX: usize = SEQUENCE_MAX - 4;
const KEY_MAX: usize = 16;
const MSG_ENCODED_MAX: usize = 2732;
const MSG_MAX: usize = 2048;
const TITLE_ENCODED_MAX: usize = 256;
const TITLE_MAX: usize = 192;
const APP_MAX: usize = 32;
const ID_MAX: usize = 128;
const SEGMENT_MAX: usize = 32;
const DEPTH_MAX: usize = 8;
/// Records one terminal keeps; past this the least recently updated goes.
pub(crate) const RECORDS_MAX: usize = 256;

/// The percentage an OSC 9;4 report shows: only a set (1) or paused (4) one has one. A terminal
/// pane and a background task both read it through here.
pub(crate) fn percent_of(state: u8, progress: Option<u8>) -> Option<u8> {
    progress.filter(|_| matches!(state, 1 | 4))
}

/// What the scanner found in a terminal's output, in the order the program wrote it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    /// An OSC 7501 report's body, after `7501;`.
    Report(String),
    /// OSC 7501 `?`: the program asks whether the terminal speaks the protocol.
    Query,
    /// OSC 133 A: the shell starts a new prompt.
    PromptStart,
    /// OSC 9;4: progress state (0 remove, 1 set, 2 error, 3 indeterminate, 4 pause) and percent.
    Progress(u8, Option<u8>),
    /// `ESC c`: a full reset.
    Reset,
    /// The terminal's shell exited.
    Exited,
}

#[derive(Default)]
enum Scan {
    #[default]
    Ground,
    Esc,
    /// Inside an OSC: its body so far, and whether it ran past [`BODY_MAX`].
    Osc(Vec<u8>, bool),
    /// An `ESC` inside an OSC, which `\` makes the terminator.
    OscEsc(Vec<u8>, bool),
}

/// Finds the sequences this module reads in a terminal's output, across the chunks it arrives
/// in. Everything else passes by untouched; the screen reads the same bytes.
#[derive(Default)]
pub(crate) struct Scanner {
    state: Scan,
}

impl Scanner {
    pub(crate) fn feed(&mut self, bytes: &[u8], out: &mut Vec<Event>) {
        let mut i = 0;
        while i < bytes.len() {
            if matches!(self.state, Scan::Ground) {
                // Most output holds no escape at all.
                match bytes[i..].iter().position(|b| *b == 0x1b) {
                    Some(at) => {
                        i += at + 1;
                        self.state = Scan::Esc;
                    }
                    None => return,
                }
                continue;
            }
            let b = bytes[i];
            i += 1;
            self.state = match std::mem::take(&mut self.state) {
                Scan::Ground => unreachable!("handled above"),
                Scan::Esc => match b {
                    b']' => Scan::Osc(Vec::new(), false),
                    b'c' => {
                        out.push(Event::Reset);
                        Scan::Ground
                    }
                    0x1b => Scan::Esc,
                    _ => Scan::Ground,
                },
                Scan::Osc(body, over) => match b {
                    0x07 => {
                        finish(&body, over, out);
                        Scan::Ground
                    }
                    0x1b => Scan::OscEsc(body, over),
                    // CAN and SUB cancel the sequence.
                    0x18 | 0x1a => Scan::Ground,
                    _ => push(body, over, b),
                },
                Scan::OscEsc(body, over) => match b {
                    b'\\' => {
                        finish(&body, over, out);
                        Scan::Ground
                    }
                    // Any other byte ends the OSC unfinished and starts a new escape.
                    b']' => Scan::Osc(Vec::new(), false),
                    b'c' => {
                        out.push(Event::Reset);
                        Scan::Ground
                    }
                    0x1b => Scan::Esc,
                    _ => Scan::Ground,
                },
            };
        }
    }
}

fn push(mut body: Vec<u8>, over: bool, b: u8) -> Scan {
    if over || body.len() >= BODY_MAX {
        // Only the start matters for a sequence this module does not read (a clipboard write can
        // run to megabytes); the body is dropped either way.
        body.truncate(8);
        return Scan::Osc(body, true);
    }
    body.push(b);
    Scan::Osc(body, false)
}

fn finish(body: &[u8], over: bool, out: &mut Vec<Event>) {
    if let Some(rest) = body.strip_prefix(b"7501;") {
        if over {
            tracing::debug!(bytes_over = BODY_MAX, "program status report discarded: sequence too long");
            return;
        }
        match std::str::from_utf8(rest) {
            Ok("?") => out.push(Event::Query),
            Ok(rest) => out.push(Event::Report(rest.to_string())),
            Err(_) => tracing::debug!("program status report discarded: not UTF-8"),
        }
    } else if body == b"133;A" || body.starts_with(b"133;A;") {
        out.push(Event::PromptStart);
    } else if let Some(rest) = body.strip_prefix(b"9;4;").filter(|_| !over) {
        let text = String::from_utf8_lossy(rest);
        let mut fields = text.split(';');
        let state = fields.next().and_then(|s| s.trim().parse::<u8>().ok());
        let progress = fields.next().and_then(|s| s.trim().parse::<u8>().ok()).map(|p| p.min(100));
        if let Some(state) = state.filter(|s| *s <= 4) {
            out.push(Event::Progress(state, progress));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum State {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Working => "working",
            State::Done => "done",
            State::Blocked => "blocked",
            State::Error => "error",
        }
    }

    /// Working and blocked describe a program that is running, so they end with it.
    fn ends_with_program(self) -> bool {
        matches!(self, State::Idle | State::Working | State::Blocked)
    }

    /// Done and error wait for the person to see them.
    fn waits_to_be_seen(self) -> bool {
        matches!(self, State::Done | State::Error)
    }
}

/// One report, checked against every rule and limit before anything is stored.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Report {
    /// None for `clear`.
    pub state: Option<State>,
    /// Empty for the root record.
    pub id: String,
    pub kind: Option<&'static str>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

fn value_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"_.,+/=-".contains(&c)
}

fn name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"_.+-".contains(&c)
}

/// Decode a free-text value: standard base64 of one line of UTF-8, padding optional.
fn text(encoded: &str, encoded_max: usize, max: usize, key: &str) -> Result<String, String> {
    if encoded.len() > encoded_max {
        return Err(format!("{key} is over {encoded_max} bytes encoded"));
    }
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let bytes = engine.decode(encoded).map_err(|_| format!("{key} is not base64"))?;
    if bytes.len() > max {
        return Err(format!("{key} is over {max} bytes"));
    }
    let text = String::from_utf8(bytes).map_err(|_| format!("{key} is not UTF-8"))?;
    if text.chars().any(char::is_control) {
        return Err(format!("{key} holds a control character"));
    }
    Ok(text)
}

/// A blocked record's kind. An alias, so serde does not read the `&str` as borrowed from the
/// input.
type Kind = Option<&'static str>;

/// The blocked kinds the protocol names.
fn kind_named(name: &str) -> Option<&'static str> {
    ["permission", "question", "auth"].into_iter().find(|k| *k == name)
}

/// A carried record's kind, as one of [`kind_named`]'s; any other name is dropped.
fn blocked_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Kind, D::Error> {
    let name: Option<String> = serde::Deserialize::deserialize(d)?;
    Ok(name.as_deref().and_then(kind_named))
}

/// Read an OSC 7501 body. An error discards the whole report.
pub(crate) fn parse(body: &str) -> Result<Report, String> {
    let mut pairs: BTreeMap<&str, &str> = BTreeMap::new();
    for pair in body.split(':') {
        let Some((key, value)) = pair.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        if key.len() > KEY_MAX {
            return Err(format!("a key is over {KEY_MAX} bytes"));
        }
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_lowercase()) {
            continue;
        }
        if !value.bytes().all(value_char) {
            // Skipping a bad id would fall back to the root record and let it overwrite that.
            if key == "id" {
                return Err(format!("bad id {value:?}"));
            }
            continue;
        }
        pairs.insert(key, value);
    }
    let state = match pairs.get("state").copied() {
        Some("idle") => Some(State::Idle),
        Some("working") => Some(State::Working),
        Some("done") => Some(State::Done),
        Some("blocked") => Some(State::Blocked),
        Some("error") => Some(State::Error),
        Some("clear") => None,
        Some(other) => return Err(format!("unknown state {other:?}")),
        None => return Err("no state".into()),
    };
    let id = pairs.get("id").copied().unwrap_or("");
    if pairs.contains_key("id") {
        let segments: Vec<&str> = id.split('/').collect();
        if id.len() > ID_MAX
            || segments.len() > DEPTH_MAX
            || segments
                .iter()
                .any(|s| s.is_empty() || s.len() > SEGMENT_MAX || !s.bytes().all(name_char))
        {
            return Err(format!("bad id {id:?}"));
        }
    }
    let app = match pairs.get("app") {
        Some(app) if app.len() > APP_MAX => return Err(format!("app is over {APP_MAX} bytes")),
        Some(app) => Some(app.to_string()).filter(|a| !a.is_empty() && a.bytes().all(name_char)),
        None => None,
    };
    let msg = pairs.get("msg").map(|m| text(m, MSG_ENCODED_MAX, MSG_MAX, "msg")).transpose()?;
    let title = pairs
        .get("title")
        .map(|t| text(t, TITLE_ENCODED_MAX, TITLE_MAX, "title"))
        .transpose()?;
    let kind = match state {
        Some(State::Blocked) => pairs.get("kind").copied().and_then(kind_named),
        _ => None,
    };
    let progress = pairs
        .get("progress")
        .filter(|_| matches!(state, Some(State::Working | State::Blocked)))
        .and_then(|p| p.parse::<u8>().ok())
        .filter(|p| *p <= 100);
    Ok(Report {
        state,
        id: id.to_string(),
        kind,
        progress,
        app,
        title,
        msg,
    })
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Record {
    pub state: State,
    #[serde(deserialize_with = "blocked_kind")]
    pub kind: Kind,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
    /// The terminal's foreground process when the report arrived.
    pub owner: Option<u32>,
    /// When it was last written, counted in reports, for evicting the oldest.
    updated: u64,
}

impl Record {
    fn status(&self) -> PaneStatus {
        match self.state {
            State::Blocked => PaneStatus::NeedsYou {
                waiting: 1,
                reason: self.msg.clone().or_else(|| self.kind.map(str::to_owned)),
            },
            State::Error => PaneStatus::Stopped { reason: self.msg.clone() },
            State::Working => PaneStatus::Working { progress: self.progress, note: None, phase: None },
            State::Done => PaneStatus::Done,
            State::Idle => PaneStatus::Idle,
        }
    }
}

/// One terminal's records, by id (empty for the root record).
/// Carried across a re-exec (`handoff`), so a program's last report still shows.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Records {
    records: BTreeMap<String, Record>,
    written: u64,
    /// Set by the first OSC 7501 report, which ends OSC 9;4's mapping until a full reset: a mapped
    /// progress report would replace the root record and wipe a real report's kind and message.
    reported: bool,
}

impl Records {
    /// The pane status the records come to: the highest by rank, waiting counts added.
    pub(crate) fn status(&self) -> Option<PaneStatus> {
        PaneStatus::of_space(self.records.values().map(Record::status))
    }

    fn put(&mut self, id: String, state: State, report: Option<Report>, owner: Option<u32>) {
        self.written += 1;
        if !self.records.contains_key(&id) && self.records.len() >= RECORDS_MAX {
            if let Some(oldest) = self.records.iter().min_by_key(|(_, r)| r.updated).map(|(k, _)| k.clone()) {
                self.records.remove(&oldest);
            }
        }
        let report = report.unwrap_or(Report {
            state: Some(state),
            id: id.clone(),
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        });
        self.records.insert(
            id,
            Record {
                state,
                kind: report.kind,
                progress: report.progress,
                app: report.app,
                title: report.title,
                msg: report.msg,
                owner,
                updated: self.written,
            },
        );
    }

    /// Apply a report: replace its record whole, or clear it and every record beneath it.
    /// Returns how many records a clear removed.
    pub(crate) fn apply(&mut self, report: Report, owner: Option<u32>) -> usize {
        self.reported = true;
        match report.state {
            Some(state) => {
                self.put(report.id.clone(), state, Some(report), owner);
                0
            }
            None if report.id.is_empty() => std::mem::take(&mut self.records).len(),
            None => {
                let before = self.records.len();
                let below = format!("{}/", report.id);
                self.records.retain(|id, _| *id != report.id && !id.starts_with(&below));
                before - self.records.len()
            }
        }
    }

    /// Apply OSC 9;4 to the root record, unless a program has reported with OSC 7501.
    pub(crate) fn progress(&mut self, state: u8, progress: Option<u8>, owner: Option<u32>) -> bool {
        if self.reported {
            return false;
        }
        match state {
            0 => return self.records.remove("").is_some(),
            1 | 4 => self.put(String::new(), State::Working, None, owner),
            2 => self.put(String::new(), State::Error, None, owner),
            3 => self.put(String::new(), State::Working, None, owner),
            _ => return false,
        }
        if let Some(root) = self.records.get_mut("") {
            root.progress = percent_of(state, progress);
        }
        true
    }

    /// Drop the records of a program that is no longer running, keeping done and error; `ended`
    /// says which owners ended. Returns how many went.
    pub(crate) fn end_programs(&mut self, ended: impl Fn(Option<u32>) -> bool) -> usize {
        let before = self.records.len();
        self.records
            .retain(|_, r| !(r.state.ends_with_program() && ended(r.owner)));
        before - self.records.len()
    }

    /// Drop the done and error records: a client showed the pane. Returns how many went.
    pub(crate) fn seen(&mut self) -> usize {
        let before = self.records.len();
        self.records.retain(|_, r| !r.state.waits_to_be_seen());
        before - self.records.len()
    }

    /// A full reset: every record goes, and OSC 9;4 maps again.
    pub(crate) fn reset(&mut self) -> usize {
        self.reported = false;
        std::mem::take(&mut self.records).len()
    }
}

impl Report {
    pub(crate) fn state_name(&self) -> &'static str {
        self.state.map_or("clear", State::name)
    }
}

/// Whether process group `pgid` still has a member (one owned by another user counts). The
/// terminal's foreground is a group, and its leader can exit first (`a | b`) while `b` still runs.
pub(crate) fn alive(pgid: u32) -> bool {
    let rc = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// The feature detection reply: `?` and nothing from any report.
pub(crate) const QUERY_REPLY: &[u8] = b"\x1b]7501;?\x1b\\";

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(chunks: &[&[u8]]) -> Vec<Event> {
        let mut s = Scanner::default();
        let mut out = Vec::new();
        for c in chunks {
            s.feed(c, &mut out);
        }
        out
    }

    fn b64(s: &str) -> String {
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(s)
    }

    #[test]
    fn scanner_finds_sequences_in_order_across_chunks() {
        let events = scan(&[
            b"hi \x1b]7501;state=work",
            b"ing\x1b",
            b"\\ text \x1b]9;4;1;40\x07\x1b]0;title\x07\x1b]133;A\x07\x1b]7501;?\x1b\\\x1bc",
        ]);
        assert_eq!(
            events,
            vec![
                Event::Report("state=working".into()),
                Event::Progress(1, Some(40)),
                Event::PromptStart,
                Event::Query,
                Event::Reset,
            ]
        );
        // An OSC 9 notification and OSC 133's other marks are not ours.
        assert!(scan(&[b"\x1b]9;hello\x07\x1b]133;C\x07\x1b]133;B\x07"]).is_empty());
    }

    #[test]
    fn scanner_drops_a_sequence_over_the_limit() {
        let mut long = b"\x1b]7501;state=working:msg=".to_vec();
        long.extend(std::iter::repeat_n(b'A', SEQUENCE_MAX));
        long.extend_from_slice(b"\x07\x1b]7501;state=idle\x07");
        assert_eq!(scan(&[&long]), vec![Event::Report("state=idle".into())]);
        // Cancelled or interrupted sequences produce nothing.
        assert!(scan(&[b"\x1b]7501;state=idle\x18\x1b]7501;state=done\x1b[0m"]).is_empty());
    }

    /// project-perf's terminal output scenario: how fast the reader thread's scan runs over
    /// plain output and over output dense with colour escapes, in MB/s, against its limits.
    #[test]
    #[ignore = "a timing measure; run by project-perf in release"]
    fn scan_throughput() {
        const BYTES: usize = 64 << 20;
        let plain = b"cargo build: compiling crate number 4242 of 9000\r\n".repeat(BYTES / 50);
        let colour = b"\x1b[32mok\x1b[0m \x1b[1;31merr\x1b[0m ".repeat(BYTES / 30);
        for (name, bytes, limit) in [("plain", &plain, 2000.0), ("colour", &colour, 300.0)] {
            let mut scanner = Scanner::default();
            let mut out = Vec::new();
            let started = std::time::Instant::now();
            for chunk in bytes.chunks(16 * 1024) {
                scanner.feed(chunk, &mut out);
            }
            let mb_s = bytes.len() as f64 / 1e6 / started.elapsed().as_secs_f64();
            println!("scan {name}: {mb_s:.0} MB/s (limit {limit:.0})");
            assert!(out.is_empty());
            assert!(mb_s > limit, "{name} output scanned at {mb_s:.0} MB/s, under {limit:.0}");
        }
    }

    #[test]
    fn a_group_is_alive_while_any_member_runs_after_its_leader_exits() {
        use std::os::unix::process::CommandExt;
        // The shell leads the group and exits at once; its sleep keeps the group.
        let mut leader = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30 & exit 0"])
            .process_group(0)
            .spawn()
            .unwrap();
        let pgid = leader.id();
        leader.wait().unwrap();
        assert!(alive(pgid), "the sleep still runs in the leader's group");
        unsafe { libc::kill(-(pgid as libc::pid_t), libc::SIGKILL) };
        let gone = crate::test_support::until_hung().any(|()| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            !alive(pgid)
        });
        assert!(gone, "a group with no member left is not alive");
    }

    #[test]
    fn parse_reads_the_spec_example() {
        let r = parse("state=blocked:kind=permission:app=terraform:msg=QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/").unwrap();
        assert_eq!(r.state, Some(State::Blocked));
        assert_eq!(r.kind, Some("permission"));
        assert_eq!(r.app.as_deref(), Some("terraform"));
        assert_eq!(r.msg.as_deref(), Some("Apply 3 to add, 1 to change, 0 to destroy?"));
        assert_eq!(r.id, "");
    }

    #[test]
    fn parse_applies_every_rule() {
        // Malformed pairs are skipped, the last repeat wins, whitespace is trimmed.
        let r = parse(" state = idle :junk:=x:state=working:progress=40:kind=permission").unwrap();
        assert_eq!((r.state, r.progress, r.kind), (Some(State::Working), Some(40), None));
        // Progress out of range or on the wrong state is absent; an unknown kind is absent.
        assert_eq!(parse("state=working:progress=101").unwrap().progress, None);
        assert_eq!(parse("state=done:progress=50").unwrap().progress, None);
        assert_eq!(parse("state=blocked:kind=coffee").unwrap().kind, None);
        // An app outside its set is absent.
        assert_eq!(parse("state=idle:app=a,b").unwrap().app, None);
        // Whole-report discards.
        for bad in [
            "",
            "kind=auth",
            "state=sleeping",
            "state=idle:id=a//b",
            "state=idle:id=a b",
            &format!("state=idle:id={}", ["a"; 9].join("/")),
            &format!("state=idle:id={}", "a".repeat(33)),
            "state=idle:msg=A",
            &format!("state=idle:msg={}", b64("line\nbreak")),
            &format!("state=idle:title={}", b64(&"t".repeat(193))),
            &format!("state=idle:msg={}", "A".repeat(MSG_ENCODED_MAX + 4)),
            &format!("state=idle:app={}", "a".repeat(33)),
            &format!("state=idle:{}=x", "k".repeat(17)),
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should be discarded");
        }
        // Padding is optional.
        assert_eq!(parse(&format!("state=done:msg={}", b64("ok"))).unwrap().msg.as_deref(), Some("ok"));
        assert_eq!(parse("state=done:msg=b2s=").unwrap().msg.as_deref(), Some("ok"));
    }

    #[test]
    fn records_follow_the_lifetime_rules() {
        let mut r = Records::default();
        r.apply(parse(&format!("state=working:msg={}", b64("build"))).unwrap(), Some(10));
        r.apply(parse("state=blocked:id=eu:kind=auth").unwrap(), Some(10));
        assert_eq!(
            r.status(),
            Some(PaneStatus::NeedsYou { waiting: 1, reason: Some("auth".into()) })
        );
        // Each report replaces its record whole.
        r.apply(parse("state=done:id=eu").unwrap(), Some(10));
        assert_eq!(r.status(), Some(PaneStatus::Working { progress: None, note: None, phase: None }));
        // The program ends: working goes, done stays until seen.
        assert_eq!(r.end_programs(|owner| owner == Some(10)), 1);
        assert_eq!(r.status(), Some(PaneStatus::Done));
        assert_eq!(r.seen(), 1);
        assert_eq!(r.status(), None);
        // Clear takes the id and everything beneath it; no id takes all.
        for id in ["a", "a/b", "a/b/c", "ab"] {
            r.apply(parse(&format!("state=idle:id={id}")).unwrap(), None);
        }
        assert_eq!(r.apply(parse("state=clear:id=a").unwrap(), None), 3);
        assert_eq!(r.apply(parse("state=clear").unwrap(), None), 1);
        assert!(r.records.is_empty());
    }

    #[test]
    fn records_cap_evicts_the_least_recently_updated() {
        let mut r = Records::default();
        for n in 0..RECORDS_MAX {
            r.apply(parse(&format!("state=idle:id=r{n}")).unwrap(), None);
        }
        r.apply(parse("state=idle:id=r0").unwrap(), None);
        r.apply(parse("state=working:id=new").unwrap(), None);
        assert_eq!(r.records.len(), RECORDS_MAX);
        assert!(r.records.contains_key("r0") && !r.records.contains_key("r1"));
    }

    #[test]
    fn progress_maps_until_a_report_and_again_after_reset() {
        let mut r = Records::default();
        assert!(r.progress(1, Some(40), None));
        assert_eq!(r.status(), Some(PaneStatus::Working { progress: Some(40), note: None, phase: None }));
        assert!(r.progress(3, None, None));
        assert_eq!(r.status(), Some(PaneStatus::Working { progress: None, note: None, phase: None }));
        assert!(r.progress(0, None, None));
        assert_eq!(r.status(), None);
        r.apply(parse(&format!("state=blocked:kind=question:msg={}", b64("Name?"))).unwrap(), None);
        assert!(!r.progress(1, Some(10), None), "a real report stops the mapping");
        assert_eq!(r.status(), Some(PaneStatus::NeedsYou { waiting: 1, reason: Some("Name?".into()) }));
        assert_eq!(r.reset(), 1);
        assert!(r.progress(2, None, None));
        assert_eq!(r.status(), Some(PaneStatus::Stopped { reason: None }));
    }
}
