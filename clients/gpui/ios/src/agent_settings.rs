//! The composer row's model pill and context ring, and the sheets they open, as
//! `apple/iOS/Sources/ModelMenu.swift` and `ContextUsage.swift` draw them (HANDOFF.md §4.6): the
//! pill names the model and its effort and opens every setting the agent's harness offers; the
//! ring shows how much of the context window is in use and opens the usage card.
use crate::{
    app::Phone,
    sheet::{Detent, Page, Sheet},
};
use gpui::{Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, canvas, div, prelude::FluentBuilder as _, px, rgb};
use wheel_gpui_core::{footer, racks};
use wheel_proto::{ClientMsg, ConfigKind};

/// The pill's sides and the gap between the model and its effort.
const PILL_SIDE: f32 = 16.;
const PILL_GAP: f32 = 6.;
/// The ring, its line and the percent inside it.
const RING: f32 = 30.;
const RING_LINE: f32 = 2.5;
const RING_LABEL: f32 = 10.;
/// A settings row's height and its sides.
const ROW: f32 = 48.;
const SIDE: f32 = 20.;

impl Phone {
    /// Chat `key`'s model pill, `height` tall: the model's name and its effort in grey, opening the
    /// agent's settings sheet.
    pub(crate) fn model_pill(&self, key: &str, height: f32, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let chat = self.chats.get(key)?;
        let (name, effort) = footer::model_pill(&chat.transcript.config);
        let k = key.to_owned();
        Some(
            div()
                .id("model-pill")
                .tooltip(wheel_plugin_view::tooltip::tip("Model"))
                .min_w_0()
                .h(px(height))
                .px(px(PILL_SIDE))
                .flex()
                .items_center()
                .gap(px(PILL_GAP))
                .rounded_full()
                .bg(rgb(racks::SURFACE_RAISED))
                .text_size(px(15.))
                .cursor_pointer()
                .child(div().flex_none().text_color(rgb(racks::TEXT_PRIMARY)).child(name.unwrap_or_else(|| "Settings".into())))
                // The effort gives way first on a narrow row.
                .children(effort.map(|e| div().min_w_0().truncate().text_color(rgb(racks::TEXT_SECONDARY)).child(e)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_sheet(Sheet::Settings { key: k.clone(), open: None }, cx);
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }

    /// Chat `key`'s context ring, `width` wide: the share of the window in use in accent (orange
    /// past 80%), the percent inside; a tap opens the usage card.
    pub(crate) fn context_ring(&self, key: &str, width: f32, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let chat = self.chats.get(key)?;
        let context = chat.transcript.context;
        let fraction = context.as_ref().map_or(0., footer::fraction);
        let hot = context.as_ref().is_some_and(|c| c.percent() > 80);
        let label = context.as_ref().map_or_else(|| "–".to_owned(), |c| c.percent().to_string());
        let k = key.to_owned();
        let used = if hot { racks::NEEDS_YOU } else { racks::ACCENT };
        Some(
            div()
                .id("context-ring")
                .tooltip(wheel_plugin_view::tooltip::tip("Usage"))
                .flex_none()
                .w(px(width))
                .h(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(
                    div()
                        .relative()
                        .size(px(RING))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(canvas(|_, _, _| (), move |bounds, _, window, _| wheel_views::composer::paint_ring(bounds, fraction, RING_LINE, rgb(racks::LINE_DIVIDER), rgb(used), window)).absolute().inset_0())
                        .child(div().text_size(px(RING_LABEL)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).child(label)),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_sheet(Sheet::Usage { key: k.clone() }, cx);
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }

    /// Show or hide option `id`'s choices in the open settings sheet; another option's close.
    fn toggle_option(&mut self, id: &str) {
        let Some(Sheet::Settings { open, .. }) = &mut self.sheet else { return };
        let was = open.take();
        if let Some(was) = &was {
            self.motion.fold(format!("option {was}"), false);
        }
        if was.as_deref() != Some(id) {
            *open = Some(id.to_owned());
            self.motion.fold(format!("option {id}"), true);
        }
    }

    /// Every setting chat `key`'s harness offers, in the order it lists them; the option `open`
    /// shows its choices under it. An option the agent takes only at a turn's start is dimmed while
    /// one runs, as the server refuses it then.
    pub(crate) fn settings_sheet(&self, key: &str, open: Option<&str>, cx: &mut Context<Self>) -> Option<Page> {
        let chat = self.chats.get(key)?;
        let busy = chat.transcript.busy();
        let (server, agent) = (chat.server, chat.agent.clone());
        let mut body = div().flex().flex_col().pt(px(8.)).pb(px(14.));
        for option in &chat.transcript.config {
            let locked = footer::locked(option, busy);
            let value = footer::control_text(option);
            let k = key.to_owned();
            let id = option.id.clone();
            let shown = open == Some(option.id.as_str());
            let row = div()
                .id(gpui::ElementId::Name(format!("config-{}", option.id).into()))
                .h(px(ROW))
                .px(px(SIDE))
                .flex()
                .items_center()
                .gap(px(12.))
                .border_b_1()
                .border_color(rgb(racks::LINE_SEPARATOR))
                .text_size(px(17.))
                .when(locked, |d| d.opacity(0.4))
                .child(div().flex_1().min_w_0().truncate().text_color(rgb(racks::TEXT_PRIMARY)).child(option.name.clone()));
            let row = match &option.kind {
                ConfigKind::Select { choices, .. } if !choices.is_empty() => row
                    .child(div().flex_none().text_color(rgb(racks::TEXT_SECONDARY)).child(value))
                    .children(wheel_plugin_view::symbols::symbol(&self.symbols, crate::symbols::symbol, if shown { "chevron.up" } else { "chevron.down" }, 13., racks::TEXT_TERTIARY))
                    .when(!locked, |d| {
                        d.cursor_pointer().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.toggle_option(&id);
                                let _ = &k;
                                cx.notify();
                            }),
                        )
                    }),
                ConfigKind::Boolean { current } => {
                    let (current, agent, id) = (*current, agent.clone(), option.id.clone());
                    row.child(switch(current)).when(!locked, |d| {
                        d.cursor_pointer().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.set_config(server, &agent, &id, if current { "false" } else { "true" });
                                cx.notify();
                            }),
                        )
                    })
                }
                ConfigKind::Select { .. } => row.child(div().flex_none().text_color(rgb(racks::TEXT_SECONDARY)).child(value)),
                ConfigKind::Unknown => row.child(div().flex_none().text_color(rgb(racks::TEXT_SECONDARY)).child("Not shown on this iPhone")),
            };
            body = body.child(row);
            let grown = self.motion.grown(&format!("option {}", option.id));
            if (shown || grown.is_some()) && let ConfigKind::Select { current, choices } = &option.kind {
                let mut list = div().flex().flex_col();
                for choice in choices {
                    let (agent, id, value) = (agent.clone(), option.id.clone(), choice.value.clone());
                    let picked = &choice.value == current;
                    list = list.child(
                        div()
                            .id(gpui::ElementId::Name(format!("choice-{}-{}", option.id, choice.value).into()))
                            .h(px(44.))
                            .pl(px(SIDE + 16.))
                            .pr(px(SIDE))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(16.))
                            .cursor_pointer()
                            .bg(rgb(racks::SURFACE_CARD))
                            .child(div().flex_1().min_w_0().truncate().child(choice.name.clone()))
                            .when(picked, |d| d.children(wheel_plugin_view::symbols::symbol(&self.symbols, crate::symbols::symbol, "checkmark", 14., racks::ACCENT)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.set_config(server, &agent, &id, &value);
                                    this.toggle_option(&id);
                                    cx.notify();
                                }),
                            ),
                    );
                }
                body = match grown {
                    Some(share) => body.child(wheel_views::reveal::reveal(format!("option {}", option.id), share, list)),
                    None => body.child(list),
                };
            }
        }
        let locked: Vec<&str> = chat.transcript.config.iter().filter(|o| footer::locked(o, busy)).map(|o| o.name.as_str()).collect();
        if !locked.is_empty() {
            body = body.child(
                div()
                    .px(px(SIDE))
                    .pt(px(10.))
                    .text_size(px(13.))
                    .text_color(rgb(racks::TEXT_SECONDARY))
                    .child(format!("{} can be changed when the turn ends. The agent takes it only at the start of a turn.", locked.join(", "))),
            );
        }
        if chat.transcript.config.is_empty() {
            body = body.child(div().px(px(SIDE)).pt(px(14.)).text_size(px(16.)).text_color(rgb(racks::TEXT_SECONDARY)).child("The agent offers no settings."));
        }
        Some(("Settings".into(), false, Detent::Medium, body.into_any_element()))
    }

    /// Chat `key`'s usage card: its model and effort, its folder, and how much of its context
    /// window is in use.
    pub(crate) fn usage_sheet(&self, key: &str) -> Option<Page> {
        let chat = self.chats.get(key)?;
        let t = &chat.transcript;
        let row = |label: &str, value: String| {
            div().flex().items_baseline().gap(px(8.)).child(div().flex_none().w(px(92.)).text_color(rgb(racks::TEXT_SECONDARY)).child(label.to_owned())).child(div().flex_1().min_w_0().truncate().child(value))
        };
        let mut body = div().flex().flex_col().gap(px(8.)).px(px(16.)).pt(px(14.)).pb(px(10.)).text_size(px(13.)).text_color(rgb(racks::TEXT_PRIMARY));
        body = body.child(row("Model", footer::current_of("model", &t.config).unwrap_or_else(|| "-".into())));
        if let Some(effort) = footer::current_of("thought_level", &t.config) {
            body = body.child(row("Effort", effort));
        }
        body = body.child(row("Folder", t.footer.as_ref().map_or_else(|| "-".into(), footer::shown_directory)));
        body = body.child(match &t.context {
            Some(context) => {
                let pct = context.percent();
                let fraction = footer::fraction(context);
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_none().w(px(92.)).text_color(rgb(racks::TEXT_SECONDARY)).child("Context"))
                    .child(div().flex_1().h(px(6.)).rounded_full().bg(rgb(racks::LINE_DIVIDER)).child(div().h_full().rounded_full().w(gpui::relative(fraction)).bg(rgb(if pct > 80 { racks::NEEDS_YOU } else { racks::ACCENT }))))
                    .child(div().flex_none().text_color(rgb(if pct > 80 { racks::NEEDS_YOU } else { racks::TEXT_PRIMARY })).child(format!("{pct}%")))
                    .child(div().flex_none().text_color(rgb(racks::TEXT_SECONDARY)).child(format!("{} of {} tokens", thousands(context.used), thousands(context.size))))
            }
            None => row("Context", "No figure yet".into()),
        });
        Some(("Usage".into(), false, Detent::Medium, body.into_any_element()))
    }

    /// Ask wheeld to set agent `agent`'s option `config` to `value`; the pick shows when its new list arrives.
    fn set_config(&self, server: usize, agent: &str, config: &str, value: &str) {
        log::info!("wheel-ios: set {agent} {config} = {value}");
        if let Some(remote) = self.remotes.get(server) {
            remote.send(&ClientMsg::AgentConfigSet { req: None, agent: agent.to_owned(), config: config.to_owned(), value: value.to_owned() });
        }
    }
}

/// An on/off switch, as UIKit draws one.
pub(crate) fn switch(on: bool) -> gpui::Div {
    div()
        .flex_none()
        .w(px(51.))
        .h(px(31.))
        .p(px(2.))
        .rounded_full()
        .bg(rgb(if on { racks::DONE } else { racks::SURFACE_RAISED }))
        .flex()
        .when(on, |d| d.justify_end())
        .child(div().size(px(27.)).rounded_full().bg(rgb(0xFFFFFF)))
}

/// `26,666` for 26666.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_counts_group_by_thousands() {
        assert_eq!(thousands(26_666), "26,666");
        assert_eq!(thousands(1_000_000), "1,000,000");
        assert_eq!(thousands(999), "999");
    }
}
