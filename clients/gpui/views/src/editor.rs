//! The Files pane's editor colours, the same on the Mac and the iPhone.
use wheel_gpui_core::racks;

/// The editor's syntax colours: the base16-ocean dark palette the chat's code blocks draw with
/// (`markdown::highlight`), so a file and the same code in a reply match.
pub fn highlight_theme() -> gpui_component::highlighter::HighlightTheme {
    let (red, orange, yellow, green, cyan, blue, purple, brown, comment, fg) =
        ("#bf616a", "#d08770", "#ebcb8b", "#a3be8c", "#96b5b4", "#8fa1b3", "#b48ead", "#ab7967", "#65737e", "#c0c5ce");
    let c = |color: &str| serde_json::json!({"color": color});
    let style = serde_json::json!({
        "editor.foreground": fg,
        "editor.background": format!("#{:06x}", racks::PANE_BG),
        "editor.active_line.background": format!("#{:06x}", racks::SURFACE_RAISED),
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

#[cfg(test)]
mod tests {
    #[test]
    fn the_highlight_theme_parses() {
        assert!(super::highlight_theme().style.syntax.keyword.is_some());
    }
}
