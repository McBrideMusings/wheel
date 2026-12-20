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

    /// `agent`'s lines as `wheel_views::chat_lines` draws them, a press going to `toggle_chat_key`:
    /// its live chat, or with `past` that earlier conversation's, keyed `agent~past`.
    pub(super) fn line_ctx<'a>(&'a self, agent: &'a str, past: Option<&str>, cx: &mut Context<Self>) -> LineCtx<'a> {
        let weak = cx.entity().downgrade();
        let toggle: wheel_views::chat_lines::Toggle = Rc::new(move |agent, what, ix, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.toggle_chat_key(agent, what, ix);
                cx.notify();
            });
        });
        // An earlier conversation's key lives in `past_lines`, which it borrows from.
        let (key, lines) = match past.and_then(|id| self.past_lines.get_key_value(&format!("{agent}~{id}"))) {
            Some((key, l)) => (key.as_str(), Some(&*l.2)),
            None if past.is_some() => (agent, None),
            None => (agent, self.columns.get(agent).map(|c| &c.lines)),
        };
        LineCtx {
            open: self.chat_open.get(key),
            agent: key,
            lines,
            toggle,
            linked: Box::new(move |text| self.linked_text(agent, text)),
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
        // An earlier conversation is one item of the column: it is measured again whole.
        if let Some((agent, id)) = agent.split_once('~') {
            let i = self.earlier.get(agent).and_then(|e| e.list.iter().position(|p| p.id == id));
            if let (Some(i), Some(column)) = (i, self.columns.get(agent)) {
                column.state.remeasure_items(i..i + 1);
            }
            return;
        }
        let e = self.earlier_len(agent);
        if let Some(column) = self.columns.get(agent) {
            column.state.remeasure_items(e + ix..e + ix + 1);
        }
        if let Some(rows) = self.row_texts.get_mut().get_mut(agent) {
            rows.split_off(&ix);
        }
    }

    /// Lay earlier conversation `id` of `agent` out under the live chat's settings, once per
    /// store generation and layout. A past conversation is never busy.
    pub(super) fn lay_out_past(&mut self, agent: &str, id: &str) {
        let layout = self.chat_layout(agent);
        let Some(store) = self.earlier.get(agent) else { return };
        let Some(chat) = store.list.iter().find(|p| p.id == id).and_then(|p| p.chat.as_ref()) else { return };
        let key = format!("{agent}~{id}");
        if self.past_lines.get(&key).is_some_and(|l| l.0 == store.generation && l.1 == layout) {
            return;
        }
        let mut lines = Lines::default();
        relayout(&mut lines, chat, layout, false, None, true);
        self.past_lines.insert(key, (store.generation, layout, Rc::new(lines)));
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
