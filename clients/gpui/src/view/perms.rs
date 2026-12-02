//! The request card an agent pane draws above its composer, in the Racks look (HANDOFF.md §4.5):
//! what is asked, why, the request, and its buttons; Command-Return allows and Command-Delete denies
//! from the focused pane's composer (`perms::Answer::for_key`). The model is `crate::perms`.
use super::*;
use crate::tooltip::tip;
use crate::perms::{self, ANSWER_GAP, ANSWER_PAD, Answer, BUTTON, GAP, LINE, Look, MARGIN, PADDING, ToolLine};
use serde_json::{Value, json};
use wheel_proto::PermInfo;

/// The inset around the card at the top of an `agent/view` pane's body.
const VIEW_PAD: f32 = 8.;
/// What the card's insets add to its height there: its own top margin is part of the inset.
const VIEW_INSETS: f32 = 2. * VIEW_PAD - MARGIN;
/// The height an `agent/view` pane's page keeps at least while the card sits above it.
const VIEW_PAGE_LEAST: f32 = 120.;

impl Client {
    /// Send `choice` for request `id`. The card stays until `perm_resolved` comes back, from this
    /// client or any other.
    pub fn answer_perm(&mut self, id: &str, choice: &str) {
        self.log(format!("answering {id}: {choice}"));
        self.press(format!("perm {id} {choice}"));
        self.send(&ClientMsg::PermAnswer { req: None, id: id.to_owned(), choice: choice.to_owned() });
    }
    /// The request the agent pane `pane` draws above its composer (`composer_perm`), with its place among them all.
    pub fn perm_for_pane(&self, pane: &str) -> Option<(usize, &PermInfo)> {
        let leaf = self.spaces.iter().flat_map(|s| s.shown()).find(|l| l.id == pane && l.kind == "agent")?;
        self.composer_perm(leaf.agent.as_deref()?)
    }
    /// The request an agent pane draws above its composer, with its place among them all: its own
    /// agent's oldest, else the oldest of the agents whose panes its transcript carries cards for,
    /// so a person answers a carded agent where their hands already are.
    pub fn composer_perm(&self, agent: &str) -> Option<(usize, &PermInfo)> {
        let carded: Vec<&str> = self.transcripts.get(agent).map(|t| t.rows.iter().filter_map(|r| match &r.kind {
            wheel_gpui_core::transcript::Kind::Card(wheel_proto::CardRef::Pane { pane }) => Some(pane.as_str()),
            _ => None,
        }).filter_map(|pane| self.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane && l.kind == "agent").and_then(|l| l.agent.as_deref())).collect()).unwrap_or_default();
        perms::for_composer(&self.perms, agent, &carded)
    }
    /// The height `agent`'s card takes in an agent pane body `body` tall over a composer
    /// `composer` tall (`perms::fitted`), zero when its agent waits on nothing. The transcript
    /// keeps two lines at least.
    pub(super) fn card_height(&self, agent: Option<&str>, body: f32, composer: f32) -> f32 {
        let room = body - LABEL - composer - footer_height(agent.and_then(|a| self.transcripts.get(a))) - STACK_GAPS - 2. * LINE;
        agent.and_then(|a| self.composer_perm(a)).map_or(0., |(_, perm)| perms::fitted(perm, self.perm_tool(perm).as_ref(), room))
    }
    /// The room the card of `agent`'s oldest waiting request takes at the top of an `agent/view`
    /// pane's body `body` tall, insets included; zero while it waits on nothing. The pane's native
    /// view is placed under it, and its page keeps `VIEW_PAGE_LEAST` at least.
    pub(super) fn view_card_height(&self, agent: Option<&str>, body: f32) -> f32 {
        let room = body - VIEW_PAGE_LEAST - VIEW_INSETS;
        agent.and_then(|a| perms::waiting(&self.perms, a)).map_or(0., |(_, perm)| perms::fitted(perm, self.perm_tool(perm).as_ref(), room) + VIEW_INSETS)
    }
    /// The card an `agent/view` pane draws above its page, `view_card_height` tall, while its
    /// agent waits on a request. The page belongs to the plugin, so it holds no answer keys.
    pub(super) fn view_card(&self, agent: Option<&str>, body: f32, cx: &mut Context<Client>) -> Option<gpui::Div> {
        let (position, perm) = perms::waiting(&self.perms, agent?)?;
        let height = self.view_card_height(agent, body) - VIEW_INSETS;
        let card = perm_card(perm, self.perm_tool(perm).as_ref(), position, self.perms.len(), false, None, height, &self.controls, cx);
        Some(div().flex_none().px(px(VIEW_PAD)).pt(px(VIEW_PAD - MARGIN)).pb(px(VIEW_PAD)).child(card))
    }
    /// The asking agent's tool line for `perm` (`perms::tool_line`), read from its transcript on
    /// every frame, so a `tool_update` that changes the row redraws the card.
    pub(super) fn perm_tool(&self, perm: &PermInfo) -> Option<ToolLine> {
        perms::tool_line(perm, &self.transcripts.get(&perm.agent)?.rows)
    }
    /// A key in the focused agent pane while its agent waits on a request: Command-Return, or
    /// Return with an empty draft, allows; Command-Delete with an empty draft, or Esc, denies (Skip,
    /// for a question). A key held
    /// down answers nothing, so a repeat that began before the card came up cannot answer it.
    pub(super) fn perm_key(&mut self, e: &KeyDownEvent) -> bool {
        let k = &e.keystroke;
        if e.is_held {
            return false;
        }
        let Some((agent, _)) = self.focused_agent() else { return false };
        let Some((_, perm)) = self.composer_perm(&agent) else { return false };
        // The composer on screen is the focused agent's, whoever asks: a draft there means Return sends it.
        let draft_empty = self.drafts.get(&agent).is_none_or(|d| d.trim().is_empty()) && !self.holds_attachments(&agent);
        let Some(answer) = Answer::for_key(&k.key, k.modifiers.platform, k.modifiers.shift || k.modifiers.control || k.modifiers.alt, draft_empty) else { return false };
        let Some(option) = answer.option(perm) else { return false };
        let (id, choice) = (perm.id.clone(), option.id.clone());
        self.answer_perm(&id, &choice);
        true
    }
    /// The splits above `pane` in its space (`Tree::splits_to`).
    pub fn splits_to(&self, pane: &str) -> Vec<crate::layout::SplitStep> {
        self.spaces.iter().find_map(|s| s.root.splits_to(pane)).unwrap_or_default()
    }
    /// How many card buttons the last frame drew for `agent`.
    pub fn perm_buttons_drawn(&self, agent: &str) -> usize {
        self.controls.borrow().iter().filter(|c| c.agent == agent && c.id.starts_with("perm:")).count()
    }
    /// What `/state` says about the card `pane` shows: the request, its place, and each button
    /// with its tooltip, as the Swift app's debug server does.
    pub fn perm_card_json(&self, pane: &str) -> Value {
        let keys = self.focus.current.as_deref() == Some(pane);
        match self.perm_for_pane(pane) {
            Some((position, perm)) => {
                let tool = self.perm_tool(perm);
                json!({
                "id": perm.id, "title": perm.title, "question": perms::is_question(perm), "position": position, "count": self.perms.len(),
                "tool_call": perm.tool_call,
                "tool": tool.as_ref().map(|t| json!({"glyph": t.glyph, "action": t.action, "content": t.content.iter().map(|l| l.text.as_str()).collect::<Vec<_>>()})),
                "height": perms::height(perm, tool.as_ref()),
                "answers": perms::answers(perm).iter().map(|o| json!({"id": o.id, "name": o.name, "description": o.description})).collect::<Vec<_>>(),
                "buttons": perms::row(perm).iter().map(|b| json!({"id": b.option.id, "kind": b.option.kind, "name": b.option.name, "prominent": b.prominent, "help": perms::help(&b.option, perm, keys)})).collect::<Vec<_>>(),
                })
            }
            None => Value::Null,
        }
    }
}


/// One line of the card, exactly `LINE` tall, cut with `…` when it is too wide.
fn line(text: &str, color: u32) -> gpui::Div {
    div().h(px(LINE)).line_height(px(LINE)).truncate().text_color(rgb(color)).child(text.to_owned())
}

/// The card's corner radius: D-Main's desktop card (docs/racks-redesign/desktop-mockups/D-Main.dc.html).
const CARD_RADIUS: f32 = 20.;
/// The command block's corner radius and side padding.
const CODE_RADIUS: f32 = 10.;
const CODE_SIDE: f32 = 10.;
/// The mono size of the command block.
const CODE_TEXT: f32 = 12.5;

/// The Racks permission card (HANDOFF.md §4.5), `height` tall (`Client::card_height`): an orange
/// dot and "Wants to run" (a question: "Asks"), with which of how many and, at the right, the asking
/// agent's tool action when `tool` has one; why; the request (a permission's in a mono command block
/// with the tool's content, a question's in plain lines and its answers), scrolling when the pane is
/// too short for them; then the buttons from the left: Deny, Allow (filled), the allowances that
/// last. `foreign` names the asking agent when it is not the pane's own. While its pane has the
/// keyboard (`keys`), Deny and Allow show their keys. Every press on a button sends `perm_answer`;
/// each button records its bounds as control `perm:<option id>`.
#[allow(clippy::too_many_arguments)]
pub(super) fn perm_card(perm: &PermInfo, tool: Option<&ToolLine>, position: usize, count: usize, keys: bool, foreign: Option<&str>, height: f32, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Div {
    use crate::racks::*;
    let agent = perm.agent.as_str();
    let button = |option: &wheel_proto::PermOption, prominent: bool, tall: bool, cx: &mut Context<Client>| {
        let (id, choice) = (perm.id.clone(), option.id.clone());
        let help = perms::help(option, perm, keys);
        let refusal = option.kind.starts_with("reject");
        let (bg, fg) = if prominent { (Some(ACCENT), crate::racks::ON_ACCENT) } else if refusal || tall { (Some(SURFACE_RAISED), TEXT_PRIMARY) } else { (None, TEXT_SECONDARY) };
        let mut b = div().id(gpui::ElementId::Name(format!("perm-{}-{}", perm.id, option.id).into())).relative().cursor_pointer().text_color(rgb(fg))
            .when_some(bg, |d, bg| d.bg(rgb(bg)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.answer_perm(&id, &choice);
                cx.stop_propagation();
            }))
            .tooltip(tip(&help))
            .child(recorded(agent, &format!("perm:{}", option.id), controls));
        if tall {
            b = b.w_full().rounded(px(10.)).px(px(12.)).py(px(ANSWER_PAD)).flex().flex_col().child(line(&option.name, TEXT_PRIMARY));
            if let Some(description) = &option.description {
                b = b.child(line(description, TEXT_SECONDARY).text_size(px(12.)));
            }
            return b;
        }
        let hint = perms::key_hint(option).filter(|_| keys);
        let hint_color: gpui::Rgba = if prominent { rgba(crate::racks::ON_ACCENT_HINT_RGBA) } else { rgb(TEXT_TERTIARY) };
        b.h(px(BUTTON)).flex_none().px(px(if bg.is_some() { 18. } else { 14. })).rounded(px(BUTTON / 2.)).flex().items_center().gap(px(5.)).text_size(px(13.))
            .when(prominent, |d| d.font_weight(FontWeight::SEMIBOLD))
            .child(option.name.clone())
            .children(hint.map(|h| div().text_size(px(11.)).font_weight(FontWeight::NORMAL).text_color(hint_color).child(h)))
    };
    let question = perms::is_question(perm);
    let mut header = div().h(px(LINE)).flex_none().flex().items_center().gap(px(8.))
        .child(div().w(px(7.)).h(px(7.)).flex_none().rounded_full().bg(rgb(NEEDS_YOU)))
        .child(line(if question { "Asks" } else { "Wants to run" }, NEEDS_YOU).flex_none().font_weight(FontWeight::SEMIBOLD));
    if let Some(who) = foreign {
        header = header.child(line(&format!("· {who}"), TEXT_SECONDARY).min_w_0());
    }
    header = header.child(div().flex_1());
    if count > 1 {
        header = header.child(div().flex_none().text_size(px(12.)).text_color(rgb(TEXT_TERTIARY)).child(format!("{position} of {count}")));
    }
    if let Some(tool) = tool {
        header = header.child(div().relative().flex_none().text_size(px(12.)).text_color(rgb(TEXT_TERTIARY)).child(tool.action).child(recorded(agent, "perm-tool", controls)));
    }
    // Never shrunk by the pane's column: the transcript above gives up the room instead.
    let mut card = div().relative().flex_none().h(px(height - MARGIN)).overflow_hidden().flex().flex_col().gap(px(GAP)).p(px(PADDING)).mt(px(MARGIN)).rounded(px(CARD_RADIUS)).bg(rgb(SURFACE_CARD))
        .border_1().border_color(rgb(PERMISSION_BORDER)).text_size(px(13.)).text_color(rgb(TEXT_PRIMARY)).child(recorded(agent, "perm-card", controls)).child(header);
    let mut middle = div().id(gpui::ElementId::Name(format!("perm-lines-{}", perm.id).into())).flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(GAP));
    let why = perms::why_lines(perm);
    if !why.is_empty() {
        let mut col = div().flex().flex_col().flex_none();
        for (i, text) in why.iter().enumerate() {
            col = col.child(line(text, if i == 0 && perm.why.reason.is_some() { TEXT_PRIMARY } else { TEXT_SECONDARY }));
        }
        middle = middle.child(col);
    }
    if question {
        let mut title = div().flex().flex_col().flex_none();
        for text in perms::title_lines(perm) {
            title = title.child(line(&text, TEXT_PRIMARY));
        }
        let mut col = div().flex().flex_col().flex_none().gap(px(ANSWER_GAP));
        for option in perms::answers(perm) {
            col = col.child(button(option, false, true, cx));
        }
        middle = middle.child(title).child(col);
    } else {
        let mut block = div().flex().flex_col().flex_none().h(px(perms::request_height(perm, tool))).py(px(perms::CODE_PAD)).px(px(CODE_SIDE)).rounded(px(CODE_RADIUS)).bg(rgb(BG_PANE))
            .font_family("Menlo").text_size(px(CODE_TEXT));
        for text in perms::title_lines(perm) {
            block = block.child(line(&text, TEXT_CODE));
        }
        for l in tool.map(|t| t.content.as_slice()).unwrap_or_default() {
            block = block.child(match l.look {
                Look::Plain => line(&l.text, TEXT_SECONDARY),
                Look::Added => line(&l.text, TEXT_CODE).bg(rgba((DONE << 8) | 0x24)),
                Look::Removed => line(&l.text, TEXT_CODE).bg(rgba((STOPPED << 8) | 0x24)),
            });
        }
        middle = middle.child(block);
    }
    card = card.child(middle);
    let row = perms::row(perm);
    if !row.is_empty() {
        let mut r = div().h(px(BUTTON)).flex_none().flex().items_center().gap(px(8.));
        for b in &row {
            r = r.child(button(&b.option, b.prominent, false, cx));
        }
        card = card.child(r);
    }
    card
}
