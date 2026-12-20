//! One tool call opened from its line, as `apple/iOS/Sources/ToolSheet.swift` draws it (HANDOFF.md
//! R11, §4.9): how it stands and how long it ran in its folder; what the agent said it does; the
//! command and its output, each with a copy button; and, for a command, a button that runs it
//! again in a terminal pane beside the agent's.
use crate::{
    app::Phone,
    sheet::{Detent, Page},
};
use gpui::{ClipboardItem, Context, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px, rgb, rgba};
use wheel_gpui_core::{footer, racks, transcript::Kind};
use wheel_proto::{ClientMsg, ToolContent};

const BADGE_RADIUS: f32 = 10.;
const BADGE_V: f32 = 3.;
const BADGE_SIDE: f32 = 9.;
const BLOCK_RADIUS: f32 = 20.;
const BLOCK_V: f32 = 14.;
const BLOCK_SIDE: f32 = 16.;
const COPY: f32 = 40.;
const LABEL_TOP: f32 = 6.;
const ACTION: f32 = 46.;
/// The most output the sheet draws; copy takes all of it.
const OUTPUT_SHOWN: usize = 20_000;

/// The sheet's title: what kind of call it is.
pub fn heading(kind: &str) -> &'static str {
    match kind {
        "execute" => "Command",
        "read" => "Read",
        "edit" => "Edit",
        "delete" => "Delete",
        "search" => "Search",
        "fetch" => "Fetch",
        "subagent" => "Agent",
        "skill" => "Skill",
        _ => "Tool call",
    }
}

/// The badge's words and colour: a final status, else Running while the call is open, else Stopped.
pub fn badge(status: &str, open: bool) -> (&'static str, u32) {
    match status {
        "completed" => ("Completed", racks::DONE),
        "failed" => ("Failed", racks::STOPPED),
        _ if open => ("Running", racks::WORKING),
        _ => ("Stopped", racks::TEXT_SECONDARY),
    }
}

/// The call's text output, whole, as copy takes it: each text, and each diff's path over its new text.
pub fn output(content: &[ToolContent]) -> String {
    content
        .iter()
        .filter_map(|c| match c {
            ToolContent::Text { text } => Some(text.clone()),
            ToolContent::Diff { path, new_text, .. } => Some(format!("{path}\n{new_text}")),
            ToolContent::Unknown => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The output as the sheet draws it: "Running…" while the call runs and has printed nothing, the
/// last `OUTPUT_SHOWN` characters of a long one.
pub fn shown_output(all: &str, open: bool) -> String {
    if all.is_empty() {
        return if open { "Running…" } else { "No output" }.into();
    }
    let count = all.chars().count();
    if count <= OUTPUT_SHOWN {
        return all.to_owned();
    }
    format!("…\n{}", all.chars().skip(count - OUTPUT_SHOWN).collect::<String>())
}

/// `path` as one shell word.
pub fn quoted(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

fn now_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0., |d| d.as_secs_f64())
}

impl Phone {
    /// Chat `key`'s tool call at transcript row `row`, read live: the call keeps running, and its
    /// output arrives while the sheet is open.
    pub(crate) fn tool_sheet(&self, key: &str, row: usize, cx: &mut Context<Self>) -> Option<Page> {
        let chat = self.chats.get(key)?;
        let r = chat.transcript.rows.iter().find(|r| r.id == row)?;
        let Kind::Tool { title, kind, status, content, detail, .. } = &r.kind else { return None };
        let (label, tone) = badge(status, r.open);
        let folder = chat.transcript.footer.as_ref().map(footer::shown_directory);
        let elapsed = r.started.map(|s| r.ended.unwrap_or_else(now_secs) - s).filter(|e| *e >= 0.);
        let meta = [elapsed.map(wheel_chat::format_elapsed), folder.clone()].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ");
        let input = detail.clone().unwrap_or_else(|| title.clone());
        let all = output(content);
        let command = kind == "execute";
        let directory = chat.transcript.footer.as_ref().map(|f| f.directory.clone()).filter(|d| !d.is_empty());
        let pane = self.remotes.get(chat.server).and_then(|r| r.layout.spaces.iter().flat_map(|s| s.all()).find(|l| l.agent.as_deref() == Some(chat.agent.as_str())).map(|l| l.id.clone()));
        let runs = self.remotes.get(chat.server).is_some_and(|r| r.offer.as_ref().is_some_and(|o| o.has("pane_run")));
        let rerun = directory.filter(|_| command && runs).zip(pane).map(|(dir, pane)| (pane, format!("cd {} && {input}", quoted(&dir))));
        let server = chat.server;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(16.))
            .px(px(14.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .child(div().flex_none().py(px(BADGE_V)).px(px(BADGE_SIDE)).rounded(px(BADGE_RADIUS)).bg(rgba(tone << 8 | 0x33)).text_color(rgb(tone)).child(label))
                    .child(div().min_w_0().truncate().text_color(rgb(racks::TEXT_SECONDARY)).child(meta)),
            );
        if detail.is_some() {
            body = body.child(div().text_size(px(18.)).line_height(px(25.)).text_color(rgb(racks::TEXT_PRIMARY)).child(title.clone()));
        }
        body = body
            .child(self.tool_block(if command { "Command" } else { "Input" }, input.clone(), input, 13., racks::SURFACE_CARD, "tool-input", cx))
            .child(self.tool_block("Output", shown_output(&all, r.open), all, 12., racks::SURFACE_OUTPUT, "tool-output", cx));
        if let Some((pane, line)) = rerun {
            body = body.child(
                div()
                    .id("tool-rerun")
                    .mt(px(BADGE_V))
                    .h(px(ACTION))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .rounded_full()
                    .bg(rgb(racks::SURFACE_CARD))
                    .cursor_pointer()
                    .child(div().font_family("Menlo").text_size(px(13.)).child(">_"))
                    .child(div().text_size(px(15.)).child("Rerun in a terminal pane"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            log::info!("wheel-ios: tool sheet rerun beside {pane}");
                            let req = this.req();
                            if let Some(remote) = this.remotes.get(server) {
                                remote.send(&ClientMsg::PaneRun { req: Some(req), pane: pane.clone(), command: line.clone(), focus: false, site: None, exec: false });
                            }
                            this.close_sheet();
                            cx.notify();
                        }),
                    ),
            );
        }
        Some((heading(kind).into(), false, Detent::Large, body.into_any_element()))
    }

    /// A labelled code block with a copy button at the end of its label.
    #[allow(clippy::too_many_arguments)] // two call sites; each is a distinct part of the block
    fn tool_block(&self, label: &'static str, text: String, copy: String, size: f32, fill: u32, id: &'static str, cx: &mut Context<Self>) -> gpui::Div {
        let icon = wheel_plugin_view::symbols::symbol(&self.symbols, crate::symbols::symbol, "doc.on.doc", 16., racks::TEXT_CODE);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .pt(px(LABEL_TOP))
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(px(15.)).text_color(rgb(racks::TEXT_SECONDARY)).child(label))
                    .child(
                        div()
                            .id(gpui::ElementId::Name(format!("copy-{id}").into()))
                            .tooltip(wheel_plugin_view::tooltip::tip(&format!("Copy {}", label.to_lowercase())))
                            .size(px(COPY))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .children(icon)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, _, _, cx| {
                                    log::info!("wheel-ios: tool sheet copy: {label} {} bytes", copy.len());
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                }),
                            ),
                    ),
            )
            .child(
                div()
                    .py(px(BLOCK_V))
                    .px(px(BLOCK_SIDE))
                    .rounded(px(BLOCK_RADIUS))
                    .bg(rgb(fill))
                    .border_1()
                    .border_color(rgb(racks::LINE_HAIRLINE))
                    .font_family("Menlo")
                    .text_size(px(size))
                    .text_color(rgb(racks::TEXT_CODE))
                    .child(text),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sheet_reads_a_call_as_the_swift_sheet_does() {
        assert_eq!(heading("execute"), "Command");
        assert_eq!(heading("mcp"), "Tool call");
        assert_eq!(badge("pending", true).0, "Running");
        assert_eq!(badge("pending", false).0, "Stopped");
        let content = vec![ToolContent::Text { text: "one".into() }, ToolContent::Diff { path: "a.rs".into(), old_text: None, new_text: "fn a() {}".into() }];
        assert_eq!(output(&content), "one\na.rs\nfn a() {}");
        assert_eq!(shown_output("", true), "Running…");
        assert_eq!(shown_output("", false), "No output");
        let long = "x".repeat(OUTPUT_SHOWN + 5);
        assert_eq!(shown_output(&long, false).chars().count(), OUTPUT_SHOWN + 2);
        assert_eq!(quoted("it's"), "'it'\\''s'");
    }
}
