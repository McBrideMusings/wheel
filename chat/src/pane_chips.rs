//! A sent message's pane references as the chat draws them (ADR-0067): `Chips::expand` in the
//! Mac composer puts a short `[pane <server>/<pane>]` tag where the person picked a pane and the
//! pane's `wheel-pane:` block after the text; the chat shows each tag as the pane's chip and hides
//! the block.
use wheel_proto::pane_ref::{PaneRef, TAG};

/// The space a chip's tag keeps in place of each of its own, so a line break never splits a chip.
pub const NBSP: char = '\u{a0}';
/// What every chip tag starts with.
pub const OPEN: &str = "[pane\u{a0}";

/// The short tag that stands for `r` in a sent message: `[pane <server>/<pane>]`, no-break spaces inside.
pub fn chip_tag(r: &PaneRef) -> String {
    let word = |s: &str| s.chars().map(|c| if c.is_whitespace() || matches!(c, '[' | ']') { '-' } else { c }).collect::<String>();
    let server = if r.server_name.trim().is_empty() { word(&r.server_id) } else { word(&r.server_name) };
    format!("{OPEN}{server}/{}]", word(&r.pane))
}

/// A reference block's command lines, which follow its `wheel-pane:` line.
pub fn is_block_line(line: &str) -> bool {
    ["read:", "ask:", "state:", "type:", "page:", "shot:"].iter().any(|p| line.starts_with(p))
}

/// The pane a chip names.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PaneChip {
    pub server_name: String,
    /// The server's `host.id`.
    pub server_id: String,
    pub pane: String,
    pub agent: Option<String>,
    /// The pane's name when the message was sent.
    pub name: String,
}

impl From<PaneRef> for PaneChip {
    fn from(r: PaneRef) -> Self {
        PaneChip { server_name: r.server_name, server_id: r.server_id, pane: r.pane, agent: r.agent, name: r.name }
    }
}

impl From<PaneChip> for PaneRef {
    fn from(c: PaneChip) -> Self {
        PaneRef { server_name: c.server_name, server_id: c.server_id, pane: c.pane, agent: c.agent, name: c.name }
    }
}

/// A piece of a sent message: plain text, or the chip of a pane.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum MessagePiece {
    Text { text: String },
    Pane { chip: PaneChip },
    Link { url: String },
}

/// A sent message as the chat draws it: the reference blocks at its end are dropped, and each
/// `[pane <server>/<pane>]` tag they belong to becomes its pane's chip. None when the message holds
/// no block and no web link, so a tag typed by hand stays text. A link inside backticks or a code
/// fence stays text.
#[uniffi::export]
pub fn message_pieces(text: String) -> Option<Vec<MessagePiece>> {
    if !text.contains(TAG) && crate::links::find(&text).is_empty() {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let (mut body, mut refs) = (vec![], vec![]);
    let mut i = 0;
    while i < lines.len() {
        match PaneRef::parse_tag(lines[i]) {
            Some(r) => {
                refs.push(r);
                i += 1;
                while i < lines.len() && is_block_line(lines[i].trim_start()) {
                    i += 1;
                }
            }
            None => {
                body.push(lines[i]);
                i += 1;
            }
        }
    }
    let body = body.join("\n");
    let mut rest = body.trim_end();
    let mut pieces = vec![];
    while let Some((at, r, len)) = refs
        .iter()
        .filter_map(|r| {
            let tag = chip_tag(r).replace(NBSP, " ");
            rest.find(&tag).map(|at| (at, r, tag.len()))
        })
        .min_by_key(|(at, ..)| *at)
    {
        if at > 0 {
            pieces.push(MessagePiece::Text { text: rest[..at].to_owned() });
        }
        pieces.push(MessagePiece::Pane { chip: r.clone().into() });
        rest = &rest[at + len..];
    }
    if !rest.is_empty() {
        pieces.push(MessagePiece::Text { text: rest.to_owned() });
    }
    // A block whose tag the text never names (pasted alone) still shows its chip.
    for r in &refs {
        if !pieces.iter().any(|p| matches!(p, MessagePiece::Pane { chip } if PaneRef::from(chip.clone()) == *r)) {
            pieces.push(MessagePiece::Pane { chip: r.clone().into() });
        }
    }
    let pieces = link_pieces(pieces);
    pieces.iter().any(|p| !matches!(p, MessagePiece::Text { .. })).then_some(pieces)
}

/// Each text piece cut at its web links, skipping those in code.
fn link_pieces(pieces: Vec<MessagePiece>) -> Vec<MessagePiece> {
    let mut out = vec![];
    for piece in pieces {
        let MessagePiece::Text { text } = piece else {
            out.push(piece);
            continue;
        };
        let mut at = 0;
        for range in crate::links::outside_code(&text) {
            if range.start > at {
                out.push(MessagePiece::Text { text: text[at..range.start].to_owned() });
            }
            out.push(MessagePiece::Link { url: text[range.clone()].to_owned() });
            at = range.end;
        }
        if at < text.len() {
            out.push(MessagePiece::Text { text: text[at..].to_owned() });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r() -> PaneRef {
        PaneRef { server_name: "dev".into(), server_id: "id-1".into(), pane: "p19500".into(), agent: Some("w1".into()), name: "moonlight B".into() }
    }

    #[test]
    fn a_sent_tag_is_its_chip_and_its_block_is_hidden() {
        let tag = chip_tag(&r()).replace(NBSP, " ");
        let sent = format!("see {tag} now\n\n{}\nshot: wheel pane shot p19500 <file.png>", r().tag());
        assert_eq!(
            message_pieces(sent),
            Some(vec![MessagePiece::Text { text: "see ".into() }, MessagePiece::Pane { chip: r().into() }, MessagePiece::Text { text: " now".into() }])
        );
        assert_eq!(message_pieces("plain [pane dev/p1] text".into()), None);
    }

    #[test]
    fn a_sent_link_is_its_chip_except_in_code() {
        assert_eq!(
            message_pieces("see https://a.com/x now `https://b.com`".into()),
            Some(vec![MessagePiece::Text { text: "see ".into() }, MessagePiece::Link { url: "https://a.com/x".into() }, MessagePiece::Text { text: " now `https://b.com`".into() }])
        );
    }

    #[test]
    fn a_block_pasted_without_its_tag_still_shows_its_chip() {
        assert_eq!(message_pieces(r().tag()), Some(vec![MessagePiece::Pane { chip: r().into() }]));
    }
}
