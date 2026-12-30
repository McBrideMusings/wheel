//! The request an agent pane shows above its composer (the iOS app draws the same request with
//! `PermissionCard`, `PermissionChoices` and `QuestionChoices` in
//! `apple/WheelUI/Sources/WheelUI/PermissionViews.swift`): which request, which buttons in which order, which key
//! answers it, and how tall the card is so the transcript above it shrinks by exactly that much.

use crate::transcript::{Kind, Row, ToolRow, action};
use wheel_chat::mcp::McpCard;
use wheel_proto::{PermInfo, PermOption, ToolContent};

/// A question the agent put to the person: its choices are answers to it, not allowances.
pub fn is_question(perm: &PermInfo) -> bool {
    perm.options.iter().any(|o| o.kind == "answer")
}

fn rejects(kind: &str) -> bool {
    kind.starts_with("reject")
}

/// Follow wheeld's account of the waiting requests: a `status` lists them all, a request adds one
/// it does not hold, a resolution drops one. True when `message` was one of those.
pub fn follow(perms: &mut Vec<PermInfo>, message: &wheel_proto::ServerMsg) -> bool {
    use wheel_proto::ServerMsg;
    match message {
        ServerMsg::Status { perms: all, .. } => *perms = all.clone(),
        // Sent again under its id when more is known about it.
        ServerMsg::PermRequested { perm } => match perms.iter_mut().find(|p| p.id == perm.id) {
            Some(held) => *held = perm.clone(),
            None => perms.push(perm.clone()),
        },
        ServerMsg::PermResolved { id, .. } => perms.retain(|p| &p.id != id),
        _ => return false,
    }
    true
}

/// The oldest waiting request `agent` raised, with its 1-based place among every waiting request.
pub fn waiting<'a>(perms: &'a [PermInfo], agent: &str) -> Option<(usize, &'a PermInfo)> {
    perms.iter().enumerate().find(|(_, p)| p.agent == agent).map(|(i, p)| (i + 1, p))
}

/// The request an agent pane shows above its composer: `own`'s oldest, else the oldest of any agent
/// in `carded` (the agents whose panes the pane's transcript carries cards for), with its place.
pub fn for_composer<'a>(perms: &'a [PermInfo], own: &str, carded: &[&str]) -> Option<(usize, &'a PermInfo)> {
    waiting(perms, own).or_else(|| perms.iter().enumerate().find(|(_, p)| carded.contains(&p.agent.as_str())).map(|(i, p)| (i + 1, p)))
}

/// The two answers the keyboard gives a permission card (HANDOFF.md §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Deny,
    Allow,
}

impl Answer {
    /// The request's option for this answer, when it offers one: Deny is any refusal, Allow the
    /// one-time allow, else the first option that is neither a refusal, an allow-always nor a
    /// question's answer.
    pub fn option(self, perm: &PermInfo) -> Option<&PermOption> {
        let o = &perm.options;
        match self {
            Answer::Deny => o.iter().find(|x| rejects(&x.kind)),
            Answer::Allow => o.iter().find(|x| x.kind == "allow_once")
                .or_else(|| o.iter().find(|x| !rejects(&x.kind) && x.kind != "allow_always" && x.kind != "answer")),
        }
    }

    /// The answer a key in the composer gives: Command-Return allows, and so does Return with no
    /// modifier and an empty draft; Command-Delete with an empty draft denies, and so does Esc.
    /// Every other key is the draft's, so Command-Delete in a draft still deletes the line.
    pub fn for_key(key: &str, command: bool, other_modifier: bool, draft_empty: bool) -> Option<Answer> {
        match key {
            _ if other_modifier => None,
            "enter" if command || draft_empty => Some(Answer::Allow),
            "backspace" if command && draft_empty => Some(Answer::Deny),
            "escape" if !command => Some(Answer::Deny),
            _ => None,
        }
    }
}

/// The key a button shows after its name while its pane has the keyboard (HANDOFF.md §7.3).
pub fn key_hint(option: &PermOption) -> Option<&'static str> {
    match option.kind.as_str() {
        "allow_once" => Some("⌘⏎"),
        "reject_once" => Some("⌘⌫"),
        _ => None,
    }
}

/// The tooltip a button shows: its name, the rule it adds when it adds one, and its key.
pub fn help(option: &PermOption, perm: &PermInfo, keys: bool) -> String {
    let key = key_hint(option).filter(|_| keys).map(|k| format!(" ({k})")).unwrap_or_default();
    match (&perm.why.always_rule, option.kind.as_str()) {
        (Some(rule), "allow_always") => format!("{}: adds the rule {rule}{key}", option.name),
        _ => format!("{}{key}", option.name),
    }
}

/// One button on the card.
#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub option: PermOption,
    /// The one-time allow, drawn filled as the default.
    pub prominent: bool,
}

/// A permission's buttons from the left, as the Racks card has them (HANDOFF.md §4.5): the
/// refusals, the one-time allow, filled, then the allowances that last. A question has its answers
/// in a column instead and only its refusals (Skip) in the row.
pub fn row(perm: &PermInfo) -> Vec<Button> {
    let button = |o: &PermOption, prominent| Button { option: o.clone(), prominent };
    if is_question(perm) {
        return perm.options.iter().filter(|o| rejects(&o.kind)).map(|o| button(o, false)).collect();
    }
    let allow = Answer::Allow.option(perm).map(|o| o.id.clone());
    let mut out: Vec<Button> = perm.options.iter().filter(|o| rejects(&o.kind)).map(|o| button(o, false)).collect();
    out.extend(perm.options.iter().filter(|o| Some(&o.id) == allow.as_ref()).map(|o| button(o, true)));
    out.extend(perm.options.iter().filter(|o| !rejects(&o.kind) && Some(&o.id) != allow.as_ref()).map(|o| button(o, false)));
    out
}

/// The row's buttons for `hands`, and the ones a touch row keeps behind its •••.
pub fn split_row(perm: &PermInfo, hands: Hands) -> (Vec<Button>, Vec<Button>) {
    let row = row(perm);
    match hands {
        Hands::Pointer => (row, vec![]),
        Hands::Touch => row.into_iter().partition(|b| b.prominent || rejects(&b.option.kind)),
    }
}

/// A question's answers, top to bottom, each its name over its description.
pub fn answers(perm: &PermInfo) -> Vec<&PermOption> {
    perm.options.iter().filter(|o| o.kind == "answer").collect()
}

/// The command block's side padding.
pub const CODE_SIDE: f32 = 12.;
/// An answer button's side padding.
pub const ANSWER_SIDE: f32 = 12.;

/// `text` in the lines a card `width` wide draws it in, `inset` in from the card's padding on each
/// side. Every character is kept; the width of a mono character, the widest the card's text averages,
/// sets the columns, so no line is cut.
fn card_lines(text: &str, width: f32, inset: f32) -> Vec<String> {
    wrap(&text.replace('\t', "    "), ((width - 2. * (BORDER + PADDING + inset)) / MONO) as usize)
}

/// The lines under the header that say why: the agent's reason, then what made it ask, then the
/// path. True marks the reason's lines.
pub fn why_lines(perm: &PermInfo, width: f32) -> Vec<(String, bool)> {
    let w = &perm.why;
    let path = w.blocked_path.as_ref().map(|p| format!("Path: {p}"));
    [(w.reason.clone(), true), (w.decision_reason.clone(), false), (path, false)]
        .into_iter()
        .filter_map(|(text, reason)| Some((text?, reason)))
        .flat_map(|(text, reason)| card_lines(&text, width, 0.).into_iter().map(move |l| (l, reason)))
        .collect()
}

/// The request's whole title as the card draws it: in the command block, or plain for a question.
pub fn title_lines(perm: &PermInfo, width: f32) -> Vec<String> {
    card_lines(&perm.title, width, if is_question(perm) { 0. } else { CODE_SIDE })
}

/// The tool line's content wrapped into the command block, each piece keeping its line's look.
pub fn code_lines(tool: Option<&ToolLine>, width: f32) -> Vec<ContentLine> {
    tool.map(|t| t.content.as_slice()).unwrap_or_default().iter()
        .flat_map(|l| card_lines(&l.text, width, CODE_SIDE).into_iter().map(|text| ContentLine { text, look: l.look }))
        .collect()
}

/// An answer button's name lines and description lines.
pub fn answer_lines(option: &PermOption, width: f32) -> (Vec<String>, Vec<String>) {
    let lines = |text: &str| card_lines(text, width, ANSWER_SIDE);
    (lines(&option.name), option.description.as_deref().map(lines).unwrap_or_default())
}

/// The asking agent's own tool line for a request that names a tool call (ChatView.swift's
/// `PermissionTool`): the row's glyph, what the kind of call does in words (`action`), and its
/// content as lines, drawn around the request's title.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolLine {
    pub glyph: &'static str,
    pub action: &'static str,
    pub content: Vec<ContentLine>,
}

/// One line of a tool call's content as the card draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct ContentLine {
    pub text: String,
    pub look: Look,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Text the tool returned, or a diff's path.
    Plain,
    Added,
    Removed,
}

/// The tool line `perm` names in `rows`, its asking agent's transcript: the last tool row whose
/// call is the request's, as `PermissionTool` takes `chat.rows.last(where:)`. None when the request
/// names no call, the row has not arrived, or the request is a question, which never draws one;
/// the card then draws the plain title.
pub fn tool_line(perm: &PermInfo, rows: &[Row]) -> Option<ToolLine> {
    let call = perm.tool_call.as_deref().filter(|_| !is_question(perm))?;
    rows.iter().rev().find_map(|row| match &row.kind {
        Kind::Tool { id, title, kind, status, content, detail } if id == call => {
            let info = ToolRow::new(title, kind, status, content, detail.as_deref());
            Some(ToolLine { glyph: info.glyph, action: action(kind), content: content_lines(content) })
        }
        _ => None,
    })
}

/// A tool call's content as lines (WheelUI's `ContentItem`): text line by line, a diff as its path
/// then `- ` and `+ ` lines, content this client cannot show as one line. All of it: the card's
/// middle scrolls when it is taller than the pane has room for.
pub fn content_lines(content: &[ToolContent]) -> Vec<ContentLine> {
    let line = |text: String, look: Look| ContentLine { text, look };
    let mut out = vec![];
    for item in content {
        match item {
            ToolContent::Text { text } => out.extend(text.lines().map(|t| line(t.to_owned(), Look::Plain))),
            ToolContent::Diff { path, old_text, new_text } => {
                out.push(line(if old_text.is_none() { format!("{path} (new file)") } else { path.clone() }, Look::Plain));
                out.extend(old_text.as_deref().unwrap_or_default().lines().map(|t| line(format!("- {t}"), Look::Removed)));
                out.extend(new_text.lines().map(|t| line(format!("+ {t}"), Look::Added)));
            }
            // `Unknown` keeps no type name, so the line cannot say which one.
            ToolContent::Unknown => out.push(line("Content this version can't show".into(), Look::Plain)),
        }
    }
    out
}

/// The card's fixed measures, in points (WheelUI's phone card): every line has its own height, so
/// the card's height is known before it is drawn and the transcript above it gives up exactly that much.
pub const PADDING: f32 = 14.;
pub const BORDER: f32 = 1.;
pub const GAP: f32 = 10.;
/// The header line, which holds "Wants to run" at 15 points.
pub const HEADER: f32 = 20.;
pub const LINE: f32 = 16.;
/// A button for a pointer; a finger's is `TOUCH_BUTTON`.
pub const BUTTON: f32 = 32.;
pub const TOUCH_BUTTON: f32 = 44.;
/// The space between a touch row's buttons, and between the answers its ••• opens.
pub const TOUCH_GAP: f32 = 8.;

pub use crate::racks::Hands;
/// The command block's padding above and below its lines.
pub const CODE_PAD: f32 = 8.;
/// The space between a question's answer buttons.
pub const ANSWER_GAP: f32 = 4.;
/// An answer button's padding above and below its lines.
pub const ANSWER_PAD: f32 = 4.;
/// The space between the transcript and the card under it.
pub const MARGIN: f32 = 8.;

/// The MCP block's measures: its padding, the logo tile, the names' column, the space between
/// arguments and a value's line.
pub const MCP_PAD: f32 = 16.;
pub const MCP_TILE: f32 = 40.;
pub const MCP_NAME: f32 = 116.;
pub const MCP_GAP: f32 = 12.;
pub const MCP_LINE: f32 = 18.;
pub const MCP_ACTION: f32 = 20.;
pub const MCP_SUB: f32 = 16.;
/// The width of a character of the values' mono face at 13 points.
const MONO: f32 = 7.83;
/// Characters of a name, at 13 points, its column takes, and of the grey line at 12.
const NAME_COLUMNS: usize = 16;
const SUB_CHAR: f32 = 6.4;
/// The room the Read only chip and its space take.
pub const MCP_CHIP: f32 = 86.;

/// An MCP call's card with its text broken into the lines it draws, so the card's height is known
/// before it is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct McpBlock {
    pub card: McpCard,
    pub subtitle: Vec<String>,
    pub rows: Vec<McpLines>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpLines {
    pub name: Vec<String>,
    pub value: Vec<String>,
    pub note: Option<String>,
}

/// The cells a character takes in a fixed-width line: two for East Asian wide text and emoji.
fn cells(c: char) -> usize {
    match c as u32 {
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// `text` in lines of at most `columns` cells, broken after a space where there is one. Every
/// character is kept.
pub fn wrap(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(2);
    let mut out = vec![];
    for line in text.split('\n') {
        let (mut start, mut used, mut space) = (0, 0, None);
        for (at, c) in line.char_indices() {
            if used + cells(c) > columns {
                let end = space.filter(|s| *s > start).unwrap_or(at);
                out.push(line[start..end].to_owned());
                start = end;
                used = line[start..at].chars().map(cells).sum();
                space = None;
                // The word carried down may itself leave no room for this character.
                if used + cells(c) > columns {
                    out.push(line[start..at].to_owned());
                    (start, used) = (at, 0);
                }
            }
            used += cells(c);
            if c == ' ' {
                space = Some(at + 1);
            }
        }
        out.push(line[start..].to_owned());
    }
    out
}

/// The name `mcp_block` takes: none only for this machine's wheeld. A remote one goes by the name
/// its `status` reported, else (until that arrives) the one the app knows it by.
pub fn mcp_machine(remote: bool, reported: Option<&str>, known: impl FnOnce() -> String) -> Option<String> {
    remote.then(|| reported.filter(|name| !name.is_empty()).map_or_else(known, str::to_owned))
}

/// The card of an MCP request `width` wide, or nothing for any other request. `machine` names
/// wheeld's machine when it is another than this one.
pub fn mcp_block(perm: &PermInfo, machine: Option<&str>, width: f32) -> Option<McpBlock> {
    let card = wheel_chat::mcp::card(perm.why.mcp.as_ref().filter(|_| !is_question(perm))?, machine);
    let inner = width - 2. * (BORDER + PADDING + MCP_PAD);
    let beside = inner - MCP_TILE - 14. - if card.read_only { MCP_CHIP } else { 0. };
    let value = ((inner - MCP_NAME) / MONO) as usize;
    let subtitle = if card.subtitle.is_empty() { vec![] } else { wrap(&card.subtitle, (beside / SUB_CHAR) as usize) };
    let rows = card.rows.iter().map(|r| McpLines { name: wrap(&r.name, NAME_COLUMNS), value: wrap(&r.value, value), note: r.note.clone() }).collect();
    Some(McpBlock { card, subtitle, rows })
}

impl McpBlock {
    pub fn head_height(&self) -> f32 {
        MCP_TILE.max(MCP_ACTION + self.subtitle.len() as f32 * MCP_SUB)
    }

    pub fn row_height(row: &McpLines) -> f32 {
        row.name.len().max(row.value.len() + row.note.is_some() as usize) as f32 * MCP_LINE
    }

    /// The block's height: the head, then a hairline and the arguments when there are any.
    pub fn height(&self) -> f32 {
        let mut height = 2. * MCP_PAD + self.head_height();
        if !self.rows.is_empty() {
            let rows: f32 = self.rows.iter().map(Self::row_height).sum::<f32>() + (self.rows.len() - 1) as f32 * MCP_GAP;
            height += MCP_GAP + 1. + MCP_GAP + rows;
        }
        if self.card.more.is_some() {
            height += MCP_GAP + MCP_LINE;
        }
        height
    }
}

/// The request's height: a question's title lines, or a permission's command block (the title
/// and the tool's content, with `CODE_PAD` above and below).
pub fn request_height(perm: &PermInfo, tool: Option<&ToolLine>, mcp: Option<&McpBlock>, width: f32) -> f32 {
    if let Some(mcp) = mcp {
        return mcp.height();
    }
    let lines = title_lines(perm, width).len() as f32 * LINE;
    if is_question(perm) {
        return lines;
    }
    lines + code_lines(tool, width).len() as f32 * LINE + 2. * CODE_PAD
}

/// An answer button: its name's lines, its description's, and its padding.
pub fn answer_height(option: &PermOption, width: f32) -> f32 {
    let (name, description) = answer_lines(option, width);
    2. * ANSWER_PAD + (name.len() + description.len()) as f32 * LINE
}

/// The card's whole height, its margin to the composer included: the header line (which names
/// `tool`'s action, the asking agent's tool line from `tool_line`, at its right), the why lines,
/// then the request. A permission's request is a command block holding the title and the tool's
/// content; a question's is its title in plain lines.
/// `hands` sets the buttons' height; with `more` open a touch row's lasting allowances stand above it.
pub fn height(perm: &PermInfo, tool: Option<&ToolLine>, mcp: Option<&McpBlock>, width: f32, hands: Hands, more: bool) -> f32 {
    let mut sections = vec![HEADER];
    let why = why_lines(perm, width).len();
    if why > 0 {
        sections.push(why as f32 * LINE);
    }
    sections.push(request_height(perm, tool, mcp, width));
    if is_question(perm) {
        let answers = answers(perm);
        sections.push(answers.iter().map(|o| answer_height(o, width)).sum::<f32>() + ANSWER_GAP * answers.len().saturating_sub(1) as f32);
    }
    let (shown, kept) = split_row(perm, hands);
    if more && !kept.is_empty() {
        sections.push(kept.len() as f32 * TOUCH_BUTTON + (kept.len() - 1) as f32 * TOUCH_GAP);
    }
    if !shown.is_empty() {
        sections.push(hands.card_button());
    }
    2. * PADDING + sections.iter().sum::<f32>() + GAP * (sections.len() - 1) as f32 + 2. * BORDER + MARGIN
}

/// The card's height in a pane that has `room` for it: its whole height when that fits, else
/// `room`, but never less than its header and buttons, which stay while the lines between them
/// scroll.
pub fn fitted(perm: &PermInfo, tool: Option<&ToolLine>, mcp: Option<&McpBlock>, width: f32, room: f32, hands: Hands, more: bool) -> f32 {
    let buttons = if row(perm).is_empty() { 0. } else { GAP + hands.card_button() };
    let least = 2. * PADDING + HEADER + buttons + 2. * BORDER + MARGIN;
    height(perm, tool, mcp, width, hands, more).min(room.max(least))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_proto::PermWhy;

    fn option(id: &str, name: &str, kind: &str) -> PermOption {
        PermOption { id: id.into(), name: name.into(), kind: kind.into(), description: None }
    }

    fn permission() -> PermInfo {
        PermInfo {
            id: "perm-1".into(), agent: "a1".into(), title: "rm -rf build".into(), tool_call: Some("call-1".into()),
            options: vec![option("allow", "Allow", "allow_once"), option("always", "Always allow", "allow_always"), option("deny", "Deny", "reject_once")],
            why: PermWhy { reason: Some("Remove the build folder".into()), always_rule: Some("Bash(rm:*)".into()), ..PermWhy::default() },
        }
    }

    fn question() -> PermInfo {
        let mut red = option("red", "Red", "answer");
        red.description = Some("warm".into());
        PermInfo {
            id: "perm-2".into(), agent: "a1".into(), title: "Which color?".into(), tool_call: None,
            options: vec![red, option("blue", "Blue", "answer"), option("skip", "Skip", "reject_once")],
            why: PermWhy::default(),
        }
    }

    #[test]
    fn a_remote_wheeld_is_named_before_its_status_arrives() {
        let known = || "dev".to_owned();
        assert_eq!(mcp_machine(true, None, known).as_deref(), Some("dev"));
        assert_eq!(mcp_machine(true, Some(""), known).as_deref(), Some("dev"));
        assert_eq!(mcp_machine(true, Some("devbox"), known).as_deref(), Some("devbox"));
        assert_eq!(mcp_machine(false, Some("mac"), known), None);
    }

    #[test]
    fn an_mcp_block_wraps_every_character_and_counts_every_line() {
        assert_eq!(wrap("one two three", 8), ["one two ", "three"]);
        assert_eq!(wrap("abcdefghij\n\nk", 4), ["abcd", "efgh", "ij", "", "k"]);
        assert_eq!(wrap("日本語テキスト", 6), ["日本語", "テキス", "ト"]);
        let long = "word ".repeat(200) + &"x".repeat(300);
        assert_eq!(wrap(&long, 40).concat(), long, "nothing is dropped");
        assert!(wrap(&long, 40).iter().all(|l| l.len() <= 40));
        let mut perm = permission();
        assert!(mcp_block(&perm, None, 480.).is_none());
        perm.why.mcp = Some(wheel_proto::PermMcp {
            server: "claude.ai Gmail".into(), tool: "search_threads".into(), host: Some("gmailmcp.googleapis.com".into()),
            args: vec![wheel_proto::PermArg { name: "query".into(), value: "a\nb".into(), kind: "text".into(), cut: 3, ..Default::default() }],
            ..Default::default()
        }.into());
        let block = mcp_block(&perm, None, 480.).unwrap();
        assert_eq!(McpBlock::row_height(&block.rows[0]), 3. * MCP_LINE, "two lines and the note");
        assert_eq!(block.height(), 2. * MCP_PAD + MCP_TILE + 2. * MCP_GAP + 1. + 3. * MCP_LINE);
        assert!(height(&perm, None, Some(&block), 480., Hands::Pointer, false) > block.height());
    }

    #[test]
    fn keys_map_to_answers() {
        assert_eq!(Answer::for_key("enter", false, false, true), Some(Answer::Allow));
        assert_eq!(Answer::for_key("enter", false, false, false), None, "Return with a draft sends the draft");
        assert_eq!(Answer::for_key("enter", false, true, true), None, "Shift-Return is a new line");
        assert_eq!(Answer::for_key("enter", true, false, false), Some(Answer::Allow), "Command-Return allows over a draft");
        assert_eq!(Answer::for_key("backspace", true, false, true), Some(Answer::Deny));
        assert_eq!(Answer::for_key("backspace", true, false, false), None, "Command-Delete in a draft deletes the line");
        assert_eq!(Answer::for_key("backspace", false, false, true), None);
        assert_eq!(Answer::for_key("escape", false, false, false), Some(Answer::Deny));
        assert_eq!(Answer::for_key("a", false, false, true), None);
    }

    #[test]
    fn answers_pick_the_options_the_swift_card_picks() {
        let p = permission();
        assert_eq!(Answer::Allow.option(&p).map(|o| o.id.as_str()), Some("allow"));
        assert_eq!(Answer::Deny.option(&p).map(|o| o.id.as_str()), Some("deny"));
        let q = question();
        assert_eq!(Answer::Allow.option(&q), None, "Return picks no answer to a question");
        assert_eq!(Answer::Deny.option(&q).map(|o| o.id.as_str()), Some("skip"), "Esc skips a question");
    }

    #[test]
    fn the_row_puts_refusals_first_then_the_default() {
        let ids: Vec<(String, bool)> = row(&permission()).into_iter().map(|b| (b.option.id, b.prominent)).collect();
        assert_eq!(ids, [("deny".into(), false), ("allow".into(), true), ("always".into(), false)]);
        let q = question();
        assert!(is_question(&q) && !is_question(&permission()));
        assert_eq!(row(&q).into_iter().map(|b| b.option.id).collect::<Vec<_>>(), ["skip"]);
        assert_eq!(answers(&q).len(), 2);
    }

    #[test]
    fn help_names_the_rule_and_the_key() {
        let p = permission();
        assert_eq!(help(&p.options[1], &p, true), "Always allow: adds the rule Bash(rm:*)");
        assert_eq!(help(&p.options[0], &p, true), "Allow (⌘⏎)");
        assert_eq!(help(&p.options[2], &p, true), "Deny (⌘⌫)");
        assert_eq!(help(&p.options[2], &p, false), "Deny");
    }

    #[test]
    fn waiting_finds_the_agents_oldest_request_and_its_place() {
        let mut other = permission();
        other.agent = "a2".into();
        other.id = "perm-0".into();
        let perms = vec![other, permission(), question()];
        assert_eq!(waiting(&perms, "a1").map(|(n, p)| (n, p.id.as_str())), Some((2, "perm-1")));
        assert_eq!(waiting(&perms, "a3"), None);
    }

    #[test]
    fn height_counts_every_line() {
        // header, reason, the command block (title and its padding), buttons: four sections, three gaps.
        assert_eq!(height(&permission(), None, None, 480., Hands::Pointer, false), 2. * PADDING + HEADER + LINE + (LINE + 2. * CODE_PAD) + BUTTON + 3. * GAP + 2. + MARGIN);
        // header, title, two answers (one with a description), Skip.
        let answers = (8. + 2. * LINE) + (8. + LINE) + ANSWER_GAP;
        assert_eq!(height(&question(), None, None, 480., Hands::Pointer, false), 2. * PADDING + HEADER + LINE + answers + BUTTON + 3. * GAP + 2. + MARGIN);
        let mut long = permission();
        long.title = (0..10).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        assert_eq!(title_lines(&long, 480.).len(), 10);
        assert_eq!(fitted(&question(), None, None, 480., 1000., Hands::Pointer, false), height(&question(), None, None, 480., Hands::Pointer, false), "a card that fits keeps its height");
        assert_eq!(fitted(&question(), None, None, 480., 120., Hands::Pointer, false), 120.);
        assert_eq!(fitted(&question(), None, None, 480., 10., Hands::Pointer, false), 2. * PADDING + HEADER + GAP + BUTTON + 2. * BORDER + MARGIN, "the header and buttons always show");
        let mut wide = permission();
        wide.title = "word ".repeat(100);
        assert!(title_lines(&wide, 480.).len() > 1, "a long command wraps");
        assert_eq!(title_lines(&wide, 480.).concat(), wide.title, "nothing is cut");
    }

    #[test]
    fn a_touch_row_keeps_the_lasting_allowances_behind_its_more_button() {
        let (shown, kept) = split_row(&permission(), Hands::Touch);
        assert_eq!(shown.iter().map(|b| b.option.id.as_str()).collect::<Vec<_>>(), ["deny", "allow"]);
        assert_eq!(kept.iter().map(|b| b.option.id.as_str()).collect::<Vec<_>>(), ["always"]);
        assert_eq!(split_row(&permission(), Hands::Pointer).0.len(), 3);
        let shut = height(&permission(), None, None, 480., Hands::Touch, false);
        assert_eq!(shut, height(&permission(), None, None, 480., Hands::Pointer, false) + TOUCH_BUTTON - BUTTON);
        assert_eq!(height(&permission(), None, None, 480., Hands::Touch, true), shut + TOUCH_BUTTON + GAP);
    }

    fn rows(content: Vec<ToolContent>) -> Vec<Row> {
        let tool = |id: &str, title: &str, content: Vec<ToolContent>| {
            let mut row = Row::new(0, Kind::Tool { id: id.into(), title: title.into(), kind: "execute".into(), status: "pending".into(), content, detail: None }, None, None);
            row.open = true;
            row
        };
        vec![tool("call-0", "ls", vec![]), tool("call-1", "rm -rf old", vec![]), tool("call-1", "rm -rf build", content)]
    }

    #[test]
    fn the_tool_line_is_the_last_row_of_the_requests_call() {
        let text = ToolContent::Text { text: "one\ntwo\n".into() };
        let line = tool_line(&permission(), &rows(vec![text])).expect("a tool line");
        assert_eq!((line.glyph, line.action), ("›_", "Run a command"));
        assert_eq!(line.content.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        let mut none = permission();
        none.tool_call = None;
        assert_eq!(tool_line(&none, &rows(vec![])), None, "a request naming no call has no tool line");
        none.tool_call = Some("call-9".into());
        assert_eq!(tool_line(&none, &rows(vec![])), None, "a call the transcript has not shown yet has none");
        let mut asked = question();
        asked.tool_call = Some("call-1".into());
        assert_eq!(tool_line(&asked, &rows(vec![])), None, "a question draws no tool line");
        // The tool's action sits in the header; its content adds one line each to the command block.
        assert_eq!(height(&permission(), Some(&line), None, 480., Hands::Pointer, false), height(&permission(), None, None, 480., Hands::Pointer, false) + 2. * LINE);
        let bare = tool_line(&permission(), &rows(vec![])).unwrap();
        assert_eq!(height(&permission(), Some(&bare), None, 480., Hands::Pointer, false), height(&permission(), None, None, 480., Hands::Pointer, false));
    }

    #[test]
    fn content_lines_read_as_the_swift_content_items() {
        let diff = ToolContent::Diff { path: "a.rs".into(), old_text: Some("x\n".into()), new_text: "y\nz\n".into() };
        let new = ToolContent::Diff { path: "b.rs".into(), old_text: None, new_text: "w".into() };
        let lines: Vec<(String, Look)> = content_lines(&[diff, new]).into_iter().map(|l| (l.text, l.look)).collect();
        assert_eq!(lines, [("a.rs".into(), Look::Plain), ("- x".into(), Look::Removed), ("+ y".into(), Look::Added), ("+ z".into(), Look::Added),
            ("b.rs (new file)".into(), Look::Plain), ("+ w".into(), Look::Added)]);
        let long = ToolContent::Text { text: (0..20).map(|i| i.to_string()).collect::<Vec<_>>().join("\n") };
        assert_eq!(content_lines(&[long]).len(), 20, "every line shows; the card's middle scrolls");
    }

    #[test]
    fn the_composer_shows_its_own_request_before_a_carded_agents() {
        let perm = |id: &str, agent: &str| serde_json::from_value::<PermInfo>(serde_json::json!({"id": id, "agent": agent, "title": "t", "options": []})).unwrap();
        let perms = vec![perm("a", "beta"), perm("b", "lead"), perm("c", "gamma")];
        assert_eq!(for_composer(&perms, "lead", &["beta"]).map(|(n, p)| (n, p.id.as_str())), Some((2, "b")));
        assert_eq!(for_composer(&perms, "solo", &["gamma", "beta"]).map(|(n, p)| (n, p.id.as_str())), Some((1, "a")));
        assert!(for_composer(&perms, "solo", &[]).is_none());
    }
}
