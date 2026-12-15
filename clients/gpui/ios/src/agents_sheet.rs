//! Home's eye: every agent on every paired server as one column of full-width tiles, most in need
//! first within a server, under the server's name when more than one is paired
//! (`apple/iOS/Sources/AgentsTab.swift`). A tile shows the agent's logo, its conversation's title,
//! a spinner while it works and its space; then its last message, two lines, three while it waits.
//! A waiting request adds its command and Deny, Allow and an open button.
use crate::{
    app::{Phone, Route},
    sheet::{Detent, Page},
};
use gpui::{Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px, rgb, rgba};
use wheel_gpui_core::{
    agent_list::{self, AgentRow},
    header,
    perms::{self, Answer},
    racks,
};
use wheel_proto::{ClientMsg, PermInfo};

/// A tile's padding, corners and the gap between tiles.
const PAD: f32 = 14.;
const RADIUS: f32 = 14.;
const GAP: f32 = 10.;
/// The logo beside the title.
const LOGO: f32 = 18.;
/// A request's buttons.
const BUTTON: f32 = 44.;

impl Phone {
    /// The sheet's page: every server's agents.
    pub(crate) fn agents_sheet(&self, cx: &mut Context<Self>) -> Page {
        let lists: Vec<(usize, Vec<AgentRow>)> = self.remotes.iter().enumerate().map(|(i, r)| (i, agent_list::rows(&r.layout.spaces))).collect();
        let named = self.remotes.len() > 1;
        let mut body = div().flex().flex_col().gap(px(GAP)).px(px(16.)).py(px(12.));
        if lists.iter().all(|(_, rows)| rows.is_empty()) {
            body = body.child(div().w_full().py(px(24.)).flex().justify_center().text_size(px(15.)).text_color(rgb(racks::TEXT_SECONDARY)).child("No agents"));
        }
        for (server, rows) in lists.into_iter().filter(|(_, rows)| !rows.is_empty()) {
            if named {
                body = body.child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_SECONDARY)).child(self.remotes[server].name().to_owned()));
            }
            for row in &rows {
                body = body.child(self.agent_tile(server, row, false, cx));
            }
        }
        (String::new(), false, Detent::Medium, body.into_any_element())
    }

    /// The agents the open agents sheet lists that a client can attach to, as plugin keys.
    pub(crate) fn sheet_agents(&self) -> Vec<(usize, String)> {
        self.remotes.iter().enumerate().flat_map(|(i, r)| agent_list::rows(&r.layout.spaces).into_iter().filter(|a| a.attachable).map(move |a| (i, a.agent))).collect()
    }

    /// One agent's tile; `shows_state` puts its state, and a backgrounded tag, where the space would be.
    pub(crate) fn agent_tile(&self, server: usize, row: &AgentRow, shows_state: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let remote = &self.remotes[server];
        let needs_you = row.needs_you();
        let waiting: Option<PermInfo> = needs_you.then(|| remote.perms.iter().find(|p| p.agent == row.agent).cloned()).flatten();
        let chat = self.chats.get(&crate::app::plugin_key(server, &row.agent));
        let leaf = remote.layout.spaces.iter().find(|s| s.id == row.space).and_then(|s| s.all().find(|l| l.id == row.pane));
        let logo = leaf.map(|l| self.tile_source().div(header::tile(l), LOGO, 4., 8., cx));
        let title = row.title.clone().unwrap_or_else(|| row.agent.clone());
        let last = chat.and_then(|c| agent_list::last_message(&c.transcript));
        let heading = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .children(logo)
            .child(div().flex_1().min_w_0().truncate().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .when(row.working(), |d| d.child(div().flex_none().size(px(16.)).child(wheel_views::status::drawn_arc(racks::TEXT_SECONDARY))))
            .when(shows_state && row.backgrounded, |d| {
                d.child(div().flex_none().px(px(5.)).py(px(1.)).rounded(px(4.)).border_1().border_color(rgb(racks::LINE_HAIRLINE)).text_size(px(11.)).text_color(rgb(racks::TEXT_SECONDARY)).child("backgrounded"))
            })
            .child(if shows_state {
                div().flex_none().text_size(px(12.)).text_color(rgb(if needs_you { racks::NEEDS_YOU } else { racks::TEXT_SECONDARY })).child(row.rank_title())
            } else {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(rgb(racks::TEXT_SECONDARY))
                    .child(self.symbol("folder", 11., racks::TEXT_SECONDARY))
                    .child(row.space_name.clone())
            });
        let open = self.opener(server, row, cx);
        let mut tile = div()
            .id(gpui::ElementId::Name(format!("agent-tile-{}", row.pane).into()))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .p(px(PAD))
            .rounded(px(RADIUS))
            .border_1()
            .bg(if needs_you { rgba(racks::NEEDS_YOU << 8 | 0x14) } else { rgb(racks::SURFACE_CARD).into() })
            .border_color(if needs_you { rgba(racks::NEEDS_YOU << 8 | 0xB3) } else { rgb(racks::LINE_HAIRLINE).into() })
            .child(
                div()
                    .id(gpui::ElementId::Name(format!("agent-open-{}", row.pane).into()))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, {
                        let open = open.clone();
                        move |_, window, cx| open(window, cx)
                    })
                    .child(heading)
                    .children(last.map(|text| div().text_size(px(15.)).text_color(rgb(racks::TEXT_SECONDARY)).line_clamp(if needs_you { 3 } else { 2 }).child(text))),
            );
        if let Some(perm) = waiting {
            let question = perms::is_question(&perm);
            let title = perms::title_lines(&perm).join(" ");
            tile = tile.child(if question {
                div().text_size(px(15.)).line_clamp(3).child(title)
            } else {
                div().text_size(px(13.)).font_family(wheel_views::chat::MONO).text_color(rgb(racks::NEEDS_YOU)).line_clamp(3).child(title)
            });
            let mut buttons = div().flex().gap(px(GAP));
            if !question {
                for (answer, label, prominent) in [(Answer::Deny, "Deny", false), (Answer::Allow, "Allow", true)] {
                    if let Some(option) = answer.option(&perm) {
                        let (id, choice) = (perm.id.clone(), option.id.clone());
                        buttons = buttons.child(
                            choice_button(&format!("tile-{label}-{}", perm.id), prominent)
                                .child(label)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        log::info!("wheel-ios: agents: answer {id}: {choice}");
                                        if let Some(remote) = this.remotes.get(server) {
                                            remote.send(&ClientMsg::PermAnswer { req: None, id: id.clone(), choice: choice.clone() });
                                        }
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                }
            }
            buttons = buttons.child(
                choice_button(&format!("tile-open-{}", perm.id), false)
                    .tooltip(wheel_plugin_view::tooltip::tip("Open"))
                    .child(self.symbol("eye", 17., racks::ACCENT))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| open(window, cx)),
            );
            tile = tile.child(buttons);
        }
        tile
    }

    /// What a press on a tile does: close the sheet and show the agent's space at its pane.
    fn opener(&self, server: usize, row: &AgentRow, cx: &mut Context<Self>) -> std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)> {
        let (weak, space, pane, agent) = (cx.entity().downgrade(), row.space.clone(), row.pane.clone(), row.agent.clone());
        std::rc::Rc::new(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                let page = this.remotes.get(server).and_then(|r| r.space(&space)).and_then(|s| Phone::pages(s).iter().position(|l| l.id == pane));
                log::info!("wheel-ios: agents: open {agent} in {space}/{pane} (page {page:?})");
                this.close_sheet();
                this.show(Route::Space { server, space: space.clone(), page: page.unwrap_or(0) }, cx);
            });
        })
    }
}

/// A request's answer button on a tile: 44 pt tall, the tile's width shared; Allow filled.
fn choice_button(id: &str, prominent: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(id.to_owned().into()))
        .flex_1()
        .min_w_0()
        .h(px(BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .text_size(px(17.))
        .font_weight(if prominent { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
        .bg(rgb(if prominent { racks::ACCENT } else { racks::SURFACE_RAISED }))
        .text_color(rgb(if prominent { racks::ON_ACCENT } else { racks::ACCENT }))
}
