//! Wheel's icons: Lucide (ISC, `icons/LICENSE-lucide`), drawn the same by every client because the
//! icons ship as SVG inside the app (DESIGN.md › Direction). A page or a view names a Lucide icon by
//! its own name; the SF Symbol and Material names pages already use map to their Lucide match.
//! `icons/update-lucide.py` rewrites `icons/lucide.txt` from a Lucide release.
use std::collections::HashMap;
use std::sync::OnceLock;

const DATA: &str = include_str!("../icons/lucide.txt");

/// The stroke width every icon draws with, on Lucide's 24-point grid (Lucide's own is 2).
pub const STROKE: f32 = 1.75;

fn table() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| DATA.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')).collect())
}

/// SF Symbol and Material names, and the Lucide icon each draws as; `true` fills the icon's shape,
/// for an SF name ending in `.fill` whose Lucide icon is one closed shape.
const ALIASES: &[(&str, &str, bool)] = &[
    // SF Symbols
    ("play.fill", "play", true),
    ("pause.fill", "pause", true),
    ("stop.fill", "square", true),
    ("stop.circle.fill", "circle-stop", false),
    ("circle.fill", "circle", true),
    ("backward.fill", "rewind", true),
    ("backward.end.fill", "skip-back", true),
    ("forward.end.fill", "skip-forward", true),
    ("backward.frame", "step-back", false),
    ("forward.frame", "step-forward", false),
    ("arrow.uturn.backward", "undo-2", false),
    ("arrow.uturn.forward", "redo-2", false),
    ("arrow.down.to.line", "arrow-down-to-line", false),
    ("eye.slash", "eye-off", false),
    ("speaker.wave.2", "volume-2", false),
    ("speaker.slash", "volume-x", false),
    ("slider.horizontal.3", "sliders-horizontal", false),
    ("scissors", "scissors", false),
    ("forward.fill", "fast-forward", true),
    ("play.circle", "circle-play", false),
    ("pause.circle", "circle-pause", false),
    ("play.display", "monitor-play", false),
    ("display", "monitor", false),
    ("xmark", "x", false),
    ("xmark.circle", "circle-x", false),
    ("xmark.circle.fill", "circle-x", false),
    ("xmark.octagon", "octagon-x", false),
    ("checkmark", "check", false),
    ("checkmark.circle", "circle-check", false),
    ("checkmark.circle.fill", "circle-check", false),
    ("plus", "plus", false),
    ("plus.circle", "circle-plus", false),
    ("plus.rectangle.on.rectangle", "copy-plus", false),
    ("minus", "minus", false),
    ("trash", "trash-2", false),
    ("pencil", "pencil", false),
    ("square.and.pencil", "square-pen", false),
    ("house", "house", false),
    ("magnifyingglass", "search", false),
    ("gearshape", "settings", false),
    ("gearshape.fill", "settings", false),
    ("info.circle", "info", false),
    ("questionmark.circle", "circle-question-mark", false),
    ("exclamationmark.triangle", "triangle-alert", false),
    ("exclamationmark.triangle.fill", "triangle-alert", false),
    ("arrow.clockwise", "rotate-cw", false),
    ("arrow.triangle.2.circlepath", "refresh-cw", false),
    ("arrow.up", "arrow-up", false),
    ("arrow.down", "arrow-down", false),
    ("arrow.left", "arrow-left", false),
    ("arrow.right", "arrow-right", false),
    ("arrow.up.forward.square", "square-arrow-out-up-right", false),
    ("arrow.up.right.square", "square-arrow-up-right", false),
    ("arrow.up.left.and.arrow.down.right", "maximize-2", false),
    ("arrow.down.right.and.arrow.up.left", "minimize-2", false),
    ("arrow.up.and.down.and.arrow.left.and.right", "move", false),
    ("chevron.right", "chevron-right", false),
    ("chevron.left", "chevron-left", false),
    ("chevron.down", "chevron-down", false),
    ("chevron.up", "chevron-up", false),
    ("chevron.up.chevron.down", "chevrons-up-down", false),
    ("questionmark.square.dashed", "circle-question-mark", false),
    ("paperplane", "send", false),
    ("square.and.arrow.up", "share", false),
    ("square.and.arrow.down", "download", false),
    ("doc", "file", false),
    ("doc.plaintext", "file-text", false),
    ("doc.richtext", "file-type", false),
    ("doc.on.doc", "copy", false),
    ("doc.on.clipboard", "clipboard", false),
    ("folder", "folder", false),
    ("folder.fill", "folder", true),
    ("sidebar.left", "panel-left", false),
    ("ellipsis", "ellipsis", false),
    ("eye", "eye", false),
    ("globe", "globe", false),
    ("laptopcomputer", "laptop", false),
    ("iphone", "smartphone", false),
    ("server.rack", "server", false),
    ("externaldrive", "hard-drive", false),
    ("network", "network", false),
    ("cpu", "cpu", false),
    ("powersleep", "moon", false),
    ("rectangle.stack", "layers", false),
    ("square.stack", "layers", false),
    ("rectangle.on.rectangle", "copy", false),
    ("rectangle.split.2x1", "columns-2", false),
    ("rectangle.split.1x2", "rows-2", false),
    ("square.grid.2x2", "layout-grid", false),
    ("line.3.horizontal.decrease.circle", "list-filter", false),
    ("list.bullet", "list", false),
    ("bubble.left.and.text.bubble.right", "messages-square", false),
    ("bubble.left.and.bubble.right", "messages-square", false),
    ("number", "hash", false),
    ("speaker.slash.fill", "volume-x", false),
    ("speaker.wave.2.fill", "volume-1", false),
    ("speaker.wave.3.fill", "volume-2", false),
    ("mic", "mic", false),
    ("mic.fill", "mic", false),
    ("mic.slash", "mic-off", false),
    ("waveform", "audio-lines", false),
    ("terminal", "terminal", false),
    ("keyboard", "keyboard", false),
    ("command", "command", false),
    ("clock", "clock", false),
    ("bell", "bell", false),
    ("link", "link", false),
    ("lock", "lock", false),
    ("star", "star", false),
    ("star.fill", "star", true),
    ("heart", "heart", false),
    ("heart.fill", "heart", true),
    ("photo", "image", false),
    ("film", "film", false),
    ("person", "user", false),
    ("person.2", "users", false),
    ("bolt", "zap", false),
    ("tag", "tag", false),
    ("calendar", "calendar", false),
    ("bookmark", "bookmark", false),
    ("tray", "inbox", false),
    ("paperclip", "paperclip", false),
    ("wifi", "wifi", false),
    ("cloud", "cloud", false),
    ("hammer", "hammer", false),
    ("wrench", "wrench", false),
    ("ant", "bug", false),
    ("sparkles", "sparkles", false),
    ("chart.bar", "chart-column", false),
    ("shuffle", "shuffle", false),
    ("repeat", "repeat", false),
    // Material names (WheelUI's)
    ("close", "x", false),
    ("add", "plus", false),
    ("delete", "trash-2", false),
    ("edit", "pencil", false),
    ("home", "house", false),
    ("warning", "triangle-alert", false),
    ("refresh", "rotate-cw", false),
];

/// The Lucide icon `name` draws as, and whether it is filled; None for a name Lucide and the aliases lack.
pub fn resolve(name: &str) -> Option<(&'static str, bool)> {
    if let Some((_, lucide, fill)) = ALIASES.iter().find(|(n, ..)| *n == name) {
        return Some((lucide, *fill));
    }
    table().get_key_value(name).map(|(k, _)| (*k, false))
}

/// Icon `name` as an SVG `size` points square in colour 0xRRGGBB; None for a name with no Lucide match.
pub fn svg(name: &str, size: f32, color: u32) -> Option<String> {
    let (lucide, fill) = resolve(name)?;
    let body = table().get(lucide)?;
    let fill = if fill { format!("#{color:06x}") } else { "none".to_owned() };
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="{fill}" stroke="#{color:06x}" stroke-width="{STROKE}" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_alias_names_an_icon_lucide_has() {
        for (name, lucide, _) in ALIASES {
            assert!(table().contains_key(lucide), "{name} -> {lucide}");
        }
        assert!(table().len() > 2000);
    }

    #[test]
    fn an_sf_name_draws_its_lucide_match_and_a_lucide_name_draws_itself() {
        assert_eq!(resolve("gearshape"), Some(("settings", false)));
        assert_eq!(resolve("play.fill"), Some(("play", true)));
        assert_eq!(resolve("git-branch"), Some(("git-branch", false)));
        assert_eq!(resolve("no.such.symbol"), None);
        for name in ["backward.end.fill", "forward.end.fill", "backward.frame", "forward.frame", "arrow.uturn.backward", "arrow.uturn.forward", "arrow.down.to.line", "eye.slash", "speaker.wave.2", "speaker.slash", "slider.horizontal.3", "scissors", "square.and.arrow.up", "doc.on.clipboard", "chevron.up.chevron.down", "questionmark.square.dashed"] {
            assert!(svg(name, 14., 0xffffff).is_some(), "{name}");
        }
    }

    #[test]
    fn the_svg_carries_the_size_colour_and_fill() {
        let s = svg("play.fill", 16., 0x0d74ce).unwrap();
        assert!(s.contains(r#"width="16""#) && s.contains(r##"stroke="#0d74ce""##) && s.contains(r##"fill="#0d74ce""##));
        assert!(svg("eye", 14., 0xffffff).unwrap().contains(r#"fill="none""#));
    }
}
