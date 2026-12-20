//! What an agent's chat draws, from the lines the shared `wheel-chat` library lays its rows out
//! into (ADR-0067), drawn by `wheel_views::chat_lines`; this file keeps the Mac's side: the
//! `chat.*` settings, which lines the person opened, and the rows drawn again when one changes.
use super::*;
use wheel_chat::ChatLayout;
pub(super) use wheel_views::chat_lines::{Draw, LineCtx, Lines, Open, relayout};

/// The settings `wheel_chat::ChatLayout` reads.
pub(super) fn is_layout_key(key: &str) -> bool {
    matches!(key, "chat.tools.summary" | "chat.work.summary" | "chat.thinking" | "chat.edits.card" | "chat.edits.shown")
}

impl Client {
    /// The layout the `chat.*` settings give `agent`'s space, else the machine's.
    pub(super) fn chat_layout(&self, agent: &str) -> ChatLayout {
        let space = self.agent_place(agent).map(|p| p.0);
        let settings = self.chat_layouts.get(&space).or_else(|| self.chat_layouts.get(&None)).cloned().unwrap_or_default();
        wheel_chat::layout::layout_from_settings(settings)
    }

    /// `agent`'s lines as `wheel_views::chat_lines` draws them, a press going to `toggle_chat_key`.
    pub(super) fn line_ctx<'a>(&'a self, agent: &'a str, cx: &mut Context<Self>) -> LineCtx<'a> {
        let weak = cx.entity().downgrade();
        let toggle: wheel_views::chat_lines::Toggle = Rc::new(move |agent, what, ix, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.toggle_chat_key(agent, what, ix);
                cx.notify();
            });
        });
        // An edit call's right-click opens the link menu for the file it changed.
        let (client, controls) = (cx.entity().downgrade(), self.controls.clone());
        let edit: wheel_views::chat_lines::EditHook = Box::new(move |ix, path, el| {
            super::link_menu::edit_presses(el.relative(), agent, path, client.clone()).child(recorded(agent, &format!("edit:{ix}"), &controls))
        });
        LineCtx {
            agent,
            lines: self.columns.get(agent).map(|c| &c.lines),
            open: self.chat_open.get(agent),
            grow: Box::new(|_| None),
            toggle,
            linked: Box::new(move |text| self.linked_text(agent, text)),
            edit: Some(edit),
        }
    }

    /// Open or close `key` in `agent`'s chat; row `ix` is drawn again, taller or shorter.
    fn toggle_chat_key(&mut self, agent: &str, what: Open, ix: usize) {
        let open = self.chat_open.entry(agent.to_owned()).or_default();
        match what {
            Open::Flip(key) => {
                if !open.remove(&key) {
                    open.insert(key);
                }
            }
            Open::CloseDiffs(card) => {
                let prefix = format!("d{card}:");
                open.retain(|key| !key.starts_with(&prefix));
            }
        }
        self.redraw_row(agent, ix);
    }

    fn redraw_row(&mut self, agent: &str, ix: usize) {
        let e = self.earlier_len(agent);
        if let Some(column) = self.columns.get(agent) {
            column.state.remeasure_items(e + ix..e + ix + 1);
        }
        if let Some(rows) = self.row_texts.get_mut().get_mut(agent) {
            rows.split_off(&ix);
        }
    }

    /// `agent`'s chat as the library lays it out, for `GET /state`: each line's kind, the rows it
    /// stands for and its words.
    pub(super) fn chat_lines_json(&self) -> serde_json::Value {
        let now = settings::now_ms() as f64 / 1000.;
        self.columns.iter().map(|(agent, column)| {
            let lines = wheel_chat::chat_lines(column.lines.chat.clone(), column.lines.layout, column.lines.busy, now);
            (agent.clone(), serde_json::to_value(lines).unwrap_or_default())
        }).collect::<serde_json::Map<_, _>>().into()
    }
}
