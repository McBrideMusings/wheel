//! The message menu (`TranscriptSelection.swift`'s `messageMenu`, WheelUI's `MessageMenu.swift`):
//! a right-click or a control-click on the person's message or the agent's reply offers Copy
//! message, Copy message as Markdown and, after a separator, Attach message as context.
use super::*;
use crate::transcript::MessageAction;

pub const MENU_W: f32 = 240.0;
const ROW_H: f32 = 22.0;
const SEPARATOR_H: f32 = 7.0;

/// The open message menu: the row it is for, by its id (rows above it can come and go while the
/// menu is open, so an index would name another row), and where the press that opened it was.
#[derive(Clone, Debug)]
pub struct MessageMenu {
    pub agent: String,
    pub row_id: usize,
    pub x: f32,
    pub y: f32,
}

impl Client {
    /// Open the menu for row `row` of `agent`'s transcript at the press. False, and nothing
    /// opens, when the row is not a message.
    pub fn open_message_menu(&mut self, agent: &str, row: usize, x: f32, y: f32) -> bool {
        let Some(row_id) = self.transcripts.get(agent).filter(|t| t.message_markdown(row).is_some()).map(|t| t.rows[row].id) else {
            return false;
        };
        self.close_space_menu();
        self.close_pane_menu();
        self.close_title_menu();
        self.link_menu = None;
        let h = Self::message_menu_height();
        let x = x.min(self.win.viewport.0 - MENU_W - 4.).max(0.);
        let y = y.min(self.win.viewport.1 - h - 4.).max(0.);
        self.log(format!("transcript {agent}: message menu on row {row}: {}", MessageAction::lines().join(" | ")));
        self.message_menu = Some(MessageMenu { agent: agent.to_owned(), row_id, x, y });
        self.sync_sidebar_overlay();
        true
    }
    pub fn close_message_menu(&mut self) {
        if self.message_menu.take().is_some() {
            self.sync_sidebar_overlay();
        }
    }
    /// The menu a press at `point` on message row `row` opens: the link menu over a file or page
    /// link, else the message menu.
    fn open_menu_at(&mut self, agent: &str, row: usize, point: Point<Pixels>) -> bool {
        let (x, y) = (f32::from(point.x), f32::from(point.y));
        if let Some(address) = self.link_at(agent, point)
            && self.open_link_menu(agent, &address, x, y)
        {
            return true;
        }
        self.open_message_menu(agent, row, x, y)
    }
    /// Where the row with id `row_id` stands in `agent`'s transcript now.
    fn row_index(&self, agent: &str, row_id: usize) -> Option<usize> {
        self.transcripts.get(agent)?.rows.iter().position(|r| r.id == row_id)
    }
    /// The menu's height as drawn: its rows, a line for the separator, the padding.
    pub(super) fn message_menu_height() -> f32 {
        let separators = MessageAction::ALL.iter().filter(|a| a.separated_above()).count() as f32;
        // The rows, each separator, the padding and the border.
        MessageAction::ALL.len() as f32 * ROW_H + separators * SEPARATOR_H + 8. + 2.
    }
    /// Row `row`'s text as the person reads it: the person's message as typed, a reply's texts as
    /// the transcript draws them, joined by newlines, as a selection of the whole row copies.
    fn message_plain(&self, agent: &str, row: usize, cx: &mut Context<Self>) -> Option<String> {
        let t = self.transcripts.get(agent)?;
        match &t.rows.get(row)?.kind {
            Kind::User { text, .. } => Some(text.clone()),
            Kind::Reply(_) => {
                if !self.texts_kept(agent, row) {
                    drop(self.row_el(agent, row, cx));
                }
                self.kept_rows.borrow().get(agent).and_then(|rows| rows.get(&row)).map(|row| wheel_gpui_core::markdown::without_room(&row.texts.iter().map(|t| t.text.as_ref()).collect::<Vec<_>>().join("\n")))
            }
            _ => None,
        }
    }
    /// Run one menu item on the row with id `row_id` in `agent`'s transcript (`AgentChat.perform`).
    /// False when the row is gone or is not a message.
    pub fn run_message_action(&mut self, action: MessageAction, agent: &str, row_id: usize, cx: &mut Context<Self>) -> bool {
        self.close_message_menu();
        let Some(row) = self.row_index(agent, row_id) else { return false };
        let Some(markdown) = self.transcripts.get(agent).and_then(|t| t.message_markdown(row)).map(str::to_owned) else { return false };
        self.press(format!("message menu {agent} {row} {}", action.id()));
        self.log(format!("transcript {agent}: message menu {} on row {row}", action.id()));
        match action {
            MessageAction::CopyPlain => {
                let Some(plain) = self.message_plain(agent, row, cx) else { return false };
                cx.write_to_clipboard(ClipboardItem::new_string(plain));
            }
            MessageAction::CopyMarkdown => cx.write_to_clipboard(ClipboardItem::new_string(markdown)),
            MessageAction::Attach => self.attach_quote(agent, &markdown),
        }
        true
    }
    /// Quote `text` at the top of `agent`'s draft and give its composer the keyboard, so the next
    /// keys type under the quote.
    pub(super) fn attach_quote(&mut self, agent: &str, text: &str) {
        let quoted = crate::composer::attach_as_context(self.drafts.get(&self.keys.of(agent)).map(String::as_str).unwrap_or(""), text);
        self.set_draft(agent, quoted);
        let pane = self.spaces.showing(agent).next().map(|l| l.id.clone());
        if let Some(pane) = pane {
            self.focus_pane(&pane);
        }
    }
    /// The open menu, anchored at the press that opened it.
    pub fn message_menu_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let MessageMenu { agent, row_id, x, y } = self.message_menu.clone()?;
        // It occludes the rows under it, so a right press on the menu never opens another.
        let mut list = div().occlude().absolute().left(px(x)).top(px(y)).w(px(MENU_W)).py(px(4.)).rounded_md().bg(rgb(crate::racks::SURFACE_RAISED)).border_1().border_color(rgb(crate::racks::MENU_BORDER)).flex().flex_col().text_xs()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for action in MessageAction::ALL {
            if action.separated_above() {
                list = list.child(div().h(px(1.)).my(px(3.)).bg(rgb(crate::racks::MENU_BORDER)));
            }
            let agent_id = agent.clone();
            list = list.child(div().relative().h(px(ROW_H)).px(px(10.)).flex().items_center().whitespace_nowrap().overflow_hidden().text_color(rgb(crate::racks::TEXT_PRIMARY))
                .cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED))).child(action.title())
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.run_message_action(action, &agent_id, row_id, cx);
                    cx.notify();
                }))
                .child(recorded(&agent, &format!("message-menu:{}", action.id()), &self.controls)));
        }
        Some(list)
    }
    /// The message menu for `/state`.
    pub fn message_menu_json(&self) -> serde_json::Value {
        serde_json::json!({
            "open": self.message_menu.as_ref().map(|m| serde_json::json!({"agent": m.agent, "row": self.row_index(&m.agent, m.row_id), "row_id": m.row_id, "frame": [m.x, m.y, MENU_W, Self::message_menu_height()]})),
            "items": MessageAction::lines(),
        })
    }
}

/// A message row's right-click and control-click open the menu, or the link menu when the press
/// is on a file or page link; a control-click stops before the pane's own press, so it starts no
/// selection.
pub(super) fn message_presses(el: gpui::Div, agent: &str, row: usize, cx: &mut Context<Client>) -> gpui::Div {
    let (a, b) = (agent.to_owned(), agent.to_owned());
    el.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
        if this.open_menu_at(&a, row, e.position) {
            cx.stop_propagation();
            cx.notify();
        }
    }))
    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
        if e.modifiers.control && this.open_menu_at(&b, row, e.position) {
            cx.stop_propagation();
            cx.notify();
        }
    }))
}
