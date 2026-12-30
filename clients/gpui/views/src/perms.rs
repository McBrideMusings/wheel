//! The request card an agent page draws above its composer (HANDOFF.md §4.5): what is asked, why,
//! the request, and its buttons. The model and its measures are `wheel_gpui_core::perms`.
use crate::chat::Press;
use gpui::{AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement, StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder as _, px, rgb, rgba, img, ObjectFit, StyledImage as _};
use std::rc::Rc;
use std::sync::Arc;
use wheel_gpui_core::perms::{self, ANSWER_GAP, ANSWER_PAD, CODE_SIDE, GAP, HEADER, Hands, LINE, Look, MARGIN, MCP_ACTION, MCP_GAP, MCP_LINE, MCP_NAME, MCP_PAD, MCP_SUB, MCP_TILE, McpBlock, PADDING, TOUCH_GAP, ToolLine};
use wheel_gpui_core::racks::*;
use wheel_plugin_view::tooltip::tip;
use wheel_proto::{PermInfo, PermOption};

const CARD_RADIUS: f32 = 24.;
/// The command block's corner radius.
const CODE_RADIUS: f32 = 12.;
/// The mono size of the command block.
const CODE_TEXT: f32 = 13.;
const DOT: f32 = 8.;

/// Sends option `choice` for request `id`.
pub type Answer = Rc<dyn Fn(&str, &str, &mut Window, &mut App)>;

/// The header's button that opens the card over the composer, and shuts it again.
pub struct Expand {
    pub open: bool,
    pub press: Press,
    pub icon: Option<AnyElement>,
}

/// One card's request and how it is drawn.
pub struct PermCard<'a> {
    pub perm: &'a PermInfo,
    /// The asking agent's tool line (`perms::tool_line`).
    pub tool: Option<&'a ToolLine>,
    /// An MCP request's card (`perms::mcp_block`), and the server's logo once it has arrived.
    pub mcp: Option<&'a McpBlock>,
    pub logo: Option<Arc<gpui::Image>>,
    /// Which of how many requests this is.
    pub position: usize,
    pub count: usize,
    /// The page's composer has the keyboard: Deny and Allow show their keys.
    pub keys: bool,
    /// The asking agent's name when it is not the page's own.
    pub foreign: Option<&'a str>,
    /// The card's height, its margin included (`perms::fitted`).
    pub height: f32,
    /// The card's width, which its text wraps to.
    pub width: f32,
    pub hands: Hands,
    pub expand: Option<Expand>,
    /// A touch row's ••• is open, its lasting allowances shown above the row; `toggle_more` opens and shuts it.
    pub more: bool,
    pub toggle_more: Option<Press>,
    /// The ••• button's `ellipsis` symbol.
    pub more_icon: Option<AnyElement>,
    pub answer: Answer,
    /// A client's test hook riding on each part: `perm-card`, `perm-tool` and `perm:<option id>`.
    pub mark: &'a dyn Fn(&str) -> Option<AnyElement>,
}

/// One line of the card, exactly `LINE` tall, cut with `…` when it is too wide.
fn line(text: &str, color: u32) -> gpui::Div {
    div().h(px(LINE)).line_height(px(LINE)).truncate().text_color(rgb(color)).child(text.to_owned())
}

/// A line of the request itself. `perms` wraps by a mono estimate, so one drawn wider (capitals in
/// the system font, emoji) wraps again instead of ending in an ellipsis.
fn whole(text: &str, color: u32) -> gpui::Div {
    div().min_h(px(LINE)).line_height(px(LINE)).text_color(rgb(color)).child(text.to_owned())
}

/// An MCP call: the logo beside the action and where the server is, then a row per argument.
fn mcp_body(mcp: &McpBlock, logo: Option<Arc<gpui::Image>>, mark: &dyn Fn(&str) -> Option<AnyElement>) -> gpui::Div {
    let tile = div().flex_none().size(px(MCP_TILE)).rounded(px(10.)).overflow_hidden().flex().items_center().justify_center();
    let tile = match logo {
        // White, as the logos are drawn for: a dark one would vanish into the card.
        Some(logo) => tile.bg(rgb(ON_ACCENT)).p(px(5.)).child(img(logo).size_full().object_fit(ObjectFit::Contain)),
        None => tile.bg(rgb(SURFACE_RAISED)).text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT_PRIMARY)).child(mcp.card.letter.clone()),
    };
    let mut words = div().flex_1().min_w_0().flex().flex_col()
        .child(line(&mcp.card.action, TEXT_PRIMARY).h(px(MCP_ACTION)).line_height(px(MCP_ACTION)).text_size(px(16.)).font_weight(FontWeight::SEMIBOLD));
    for text in &mcp.subtitle {
        words = words.child(div().min_h(px(MCP_SUB)).line_height(px(MCP_SUB)).text_size(px(12.)).text_color(rgb(TEXT_SECONDARY)).child(text.clone()));
    }
    let mut head = div().flex().flex_none().items_center().gap(px(14.)).h(px(mcp.head_height())).child(tile).child(words);
    if mcp.card.read_only {
        head = head.child(div().flex_none().self_start().h(px(22.)).px(px(10.)).rounded_full().bg(rgba((DONE << 8) | 0x2e)).flex().items_center().text_size(px(12.)).text_color(rgb(DONE)).child("Read only"));
    }
    let mut block = div().relative().flex().flex_col().flex_none().gap(px(MCP_GAP)).p(px(MCP_PAD)).rounded(px(CODE_RADIUS)).bg(rgb(BG_PANE)).children(mark("perm-mcp")).child(head);
    if !mcp.rows.is_empty() {
        block = block.child(div().flex_none().h(px(1.)).bg(rgba((TEXT_TERTIARY << 8) | 0x40)));
    }
    let lines = |texts: &[String], color: u32| {
        div().flex().flex_col().children(texts.iter().map(|text| div().min_h(px(MCP_LINE)).line_height(px(MCP_LINE)).text_color(rgb(color)).child(text.clone())))
    };
    for row in &mcp.rows {
        let mut value = lines(&row.value, TEXT_CODE).flex_1().min_w_0().font_family("Menlo");
        if let Some(note) = &row.note {
            value = value.child(div().h(px(MCP_LINE)).line_height(px(MCP_LINE)).font_family(".SystemUIFont").text_color(rgb(NEEDS_YOU)).child(note.clone()));
        }
        block = block.child(div().flex().flex_none().items_start().child(lines(&row.name, TEXT_SECONDARY).flex_none().w(px(MCP_NAME))).child(value));
    }
    if let Some(more) = &mcp.card.more {
        block = block.child(line(more, NEEDS_YOU).h(px(MCP_LINE)).line_height(px(MCP_LINE)));
    }
    block
}

/// The card, `c.height` tall: an orange dot and "Wants to run" (a question: "Asks"), with how many
/// more wait and, at the right, the asking agent's tool action; why; the request (a permission's in
/// a mono command block with the tool's content, a question's in plain lines and its answers),
/// scrolling when the page is too short for them; then the buttons (`perms::split_row`).
pub fn perm_card(c: PermCard) -> gpui::Div {
    let perm = c.perm;
    let touch = c.hands == Hands::Touch;
    let button = |option: &PermOption, prominent: bool, tall: bool| {
        let (id, choice, answer) = (perm.id.clone(), option.id.clone(), c.answer.clone());
        let help = perms::help(option, perm, c.keys);
        let refusal = option.kind.starts_with("reject");
        let (bg, fg) = if prominent { (Some(ACCENT), ON_ACCENT) } else if refusal || tall || touch { (Some(SURFACE_RAISED), TEXT_PRIMARY) } else { (None, TEXT_SECONDARY) };
        let b = div()
            .id(gpui::ElementId::Name(format!("perm-{}-{}", perm.id, option.id).into()))
            .relative()
            .cursor_pointer()
            .text_color(rgb(fg))
            .when_some(bg, |d, bg| d.bg(rgb(bg)))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                answer(&id, &choice, window, cx);
            })
            .tooltip(tip(&help))
            .children((c.mark)(&format!("perm:{}", option.id)));
        if tall {
            let (name, description) = perms::answer_lines(option, c.width);
            return b.w_full().rounded(px(10.)).px(px(perms::ANSWER_SIDE)).py(px(ANSWER_PAD)).flex().flex_col()
                .children(name.iter().map(|t| whole(t, TEXT_PRIMARY)))
                .children(description.iter().map(|t| whole(t, TEXT_SECONDARY).text_size(px(12.))));
        }
        let hint = perms::key_hint(option).filter(|_| c.keys);
        let hint_color: gpui::Rgba = if prominent { rgba(ON_ACCENT_HINT_RGBA) } else { rgb(TEXT_TERTIARY) };
        b.h(px(c.hands.card_button()))
            .when(touch, |d| d.flex_1().min_w_0().justify_center().text_size(px(16.)))
            .when(!touch, |d| d.flex_none().px(px(if bg.is_some() { 18. } else { 14. })).text_size(px(13.)))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(5.))
            .font_weight(if prominent { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .child(option.name.clone())
            .children(hint.map(|h| div().text_size(px(11.)).font_weight(FontWeight::NORMAL).text_color(hint_color).child(h)))
    };
    let question = perms::is_question(perm);
    let mut header = div()
        .h(px(HEADER))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().w(px(DOT)).h(px(DOT)).flex_none().rounded_full().bg(rgb(NEEDS_YOU)))
        .child(div().flex_none().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(NEEDS_YOU)).child(match c.mcp {
            Some(mcp) => mcp.card.heading.clone(),
            None => if question { "Asks" } else { "Wants to run" }.to_owned(),
        }));
    if let Some(who) = c.foreign {
        header = header.child(line(&format!("· {who}"), TEXT_SECONDARY).min_w_0());
    }
    header = header.child(div().flex_1());
    if c.count > 1 {
        header = header.child(div().flex_none().text_size(px(13.)).text_color(rgb(TEXT_TERTIARY)).child(format!("+{} more", c.count - 1)));
    }
    if let Some(tool) = c.tool.filter(|_| c.mcp.is_none()) {
        header = header.child(div().relative().flex_none().text_size(px(12.)).text_color(rgb(TEXT_TERTIARY)).child(tool.action).children((c.mark)("perm-tool")));
    }
    if let Some(expand) = c.expand {
        let press = expand.press;
        header = header.child(
            div()
                .id(gpui::ElementId::Name(format!("perm-expand-{}", perm.id).into()))
                .relative()
                .flex_none()
                .size(px(HEADER))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(tip(if expand.open { "Collapse" } else { "Show the whole request" }))
                .children(expand.icon)
                .children((c.mark)("perm-expand"))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    press(window, cx);
                }),
        );
    }
    // Never shrunk by the page's column: the transcript above gives up the room instead.
    let mut card = div()
        .relative()
        .flex_none()
        .h(px(c.height - MARGIN))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .p(px(PADDING))
        .mt(px(MARGIN))
        .rounded(px(CARD_RADIUS))
        .bg(rgb(SURFACE_CARD))
        .border_1()
        .border_color(rgb(PERMISSION_BORDER))
        .text_size(px(13.))
        .text_color(rgb(TEXT_PRIMARY))
        .children((c.mark)("perm-card"))
        .child(header);
    let mut middle = div().id(gpui::ElementId::Name(format!("perm-lines-{}", perm.id).into())).flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(GAP));
    let why = perms::why_lines(perm, c.width);
    if !why.is_empty() {
        let mut col = div().flex().flex_col().flex_none();
        for (text, reason) in &why {
            col = col.child(whole(text, if *reason { TEXT_PRIMARY } else { TEXT_SECONDARY }));
        }
        middle = middle.child(col);
    }
    if question {
        let mut title = div().flex().flex_col().flex_none();
        for text in perms::title_lines(perm, c.width) {
            title = title.child(whole(&text, TEXT_PRIMARY));
        }
        let mut col = div().flex().flex_col().flex_none().gap(px(ANSWER_GAP));
        for option in perms::answers(perm) {
            col = col.child(button(option, false, true));
        }
        middle = middle.child(title).child(col);
    } else if let Some(mcp) = c.mcp {
        middle = middle.child(mcp_body(mcp, c.logo.clone(), c.mark));
    } else {
        let mut block = div()
            .flex()
            .flex_col()
            .flex_none()
            .min_h(px(perms::request_height(perm, c.tool, None, c.width)))
            .py(px(perms::CODE_PAD))
            .px(px(CODE_SIDE))
            .rounded(px(CODE_RADIUS))
            .bg(rgb(BG_PANE))
            .font_family("Menlo")
            .text_size(px(CODE_TEXT));
        for text in perms::title_lines(perm, c.width) {
            block = block.child(whole(&text, TEXT_CODE));
        }
        for l in &perms::code_lines(c.tool, c.width) {
            block = block.child(match l.look {
                Look::Plain => whole(&l.text, TEXT_SECONDARY),
                Look::Added => whole(&l.text, TEXT_CODE).bg(rgba((DONE << 8) | 0x24)),
                Look::Removed => whole(&l.text, TEXT_CODE).bg(rgba((STOPPED << 8) | 0x24)),
            });
        }
        middle = middle.child(block);
    }
    card = card.child(middle);
    let (shown, kept) = perms::split_row(perm, c.hands);
    if c.more && !kept.is_empty() {
        let mut col = div().flex_none().flex().flex_col().gap(px(TOUCH_GAP));
        for b in &kept {
            col = col.child(div().flex().child(button(&b.option, false, false)));
        }
        card = card.child(col);
    }
    if !shown.is_empty() || !kept.is_empty() {
        let mut r = div().h(px(c.hands.card_button())).flex_none().flex().items_center().gap(px(if touch { TOUCH_GAP } else { 8. }));
        for b in &shown {
            r = r.child(button(&b.option, b.prominent, false));
        }
        if let Some(toggle) = c.toggle_more.filter(|_| !kept.is_empty()) {
            r = r.child(
                div()
                    .id(gpui::ElementId::Name(format!("perm-more-{}", perm.id).into()))
                    .tooltip(tip("More answers"))
                    .flex_none()
                    .size(px(c.hands.card_button()))
                    .rounded_full()
                    .bg(rgb(if c.more { SURFACE_SELECTED } else { SURFACE_RAISED }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(c.more_icon.unwrap_or_else(|| div().child("•••").into_any_element()))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        toggle(window, cx);
                    }),
            );
        }
        card = card.child(r);
    }
    card
}
