//! An empty pane's page (`apple/iOS/Sources/PanePickerView.swift`): one list of the folder's
//! plugin panes and artifacts stacking up from the quick buttons, the pane's folder, and the search
//! field on the bottom edge. Nothing under the list moves with it. The items, the ranker and the
//! words are core's `pane_picker`, which the Mac's picker draws from too.
use crate::{
    app::{Phone, plugin_key},
    native::{self, AlertButton},
};
use gpui::{AppContext as _, Context, Entity, Focusable as _, FontWeight, HighlightStyle, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledText, Window, div, prelude::FluentBuilder as _, px, rgb};
use gpui_component::input::{Input, InputEvent, InputState};
use wheel_gpui_core::{
    layout::Leaf,
    pane_picker::{self, Hit, Item, Kind},
    racks,
};
use wheel_proto::{ArtifactInfo, ClientMsg, NewPaneKind, PluginInfo, PluginPaneRef, StartKind};

const SIDE: f32 = 16.;
const GAP: f32 = 12.;
const BUTTONS_H: f32 = 88.;
const ROW_H: f32 = 60.;
const ROW_TILE: f32 = 32.;
const RADIUS: f32 = 14.;
const FOLDER_H: f32 = 56.;
const FIELD_H: f32 = 52.;

/// What one empty pane's picker holds: its field, and the folder's listing as wheeld sent it
/// (none until it answers).
#[derive(Default)]
pub struct PickerState {
    pub field: Option<Entity<InputState>>,
    pub plugins: Option<Vec<PluginInfo>>,
    pub artifacts: Option<Vec<ArtifactInfo>>,
    pub error: Option<String>,
    pub asked: bool,
}

/// Which listing a request asked for.
#[derive(Clone, Copy, Debug)]
pub enum Listing {
    Plugins,
    Artifacts,
}

impl Phone {
    /// Ask wheeld for what empty pane `pane`'s picker lists: its folder's artifacts, and its plugin
    /// panes when wheeld offers `plugin_ls`.
    pub(crate) fn list_picker(&mut self, server: usize, pane: &str) {
        let key = plugin_key(server, pane);
        let offers_plugins = self.remotes.get(server).is_some_and(|r| r.up && r.offer.as_ref().is_some_and(|o| o.has("plugin_ls")));
        if !self.remotes.get(server).is_some_and(|r| r.up) {
            return;
        }
        let (artifacts, plugins) = (self.req(), self.req());
        let state = self.pickers.entry(key.clone()).or_default();
        state.asked = true;
        state.error = None;
        state.artifacts = None;
        if !offers_plugins {
            state.plugins = Some(vec![]);
        }
        self.picker_reqs.insert(artifacts, (key.clone(), Listing::Artifacts));
        let remote = &self.remotes[server];
        remote.send(&ClientMsg::ArtifactLs { req: Some(artifacts), space: None, pane: Some(pane.to_owned()), dir: None });
        if offers_plugins {
            self.picker_reqs.insert(plugins, (key, Listing::Plugins));
            remote.send(&ClientMsg::PluginLs { req: Some(plugins), space: None, pane: Some(pane.to_owned()), dir: None });
        }
        log::info!("wheel-ios: picker listing {pane}: asked{}", if offers_plugins { "" } else { ", wheeld has no plugin_ls" });
    }

    /// A listing's reply, or its refusal (`error`).
    pub(crate) fn on_listing(&mut self, req: u64, plugins: Option<Vec<PluginInfo>>, artifacts: Option<Vec<ArtifactInfo>>, error: Option<String>) {
        let Some((key, which)) = self.picker_reqs.remove(&req) else { return };
        let state = self.pickers.entry(key.clone()).or_default();
        match (which, error) {
            (Listing::Artifacts, Some(error)) => state.error = Some(error),
            (Listing::Plugins, Some(_)) => state.plugins = Some(vec![]),
            (Listing::Artifacts, None) => state.artifacts = artifacts,
            (Listing::Plugins, None) => state.plugins = plugins,
        }
        log::info!("wheel-ios: picker {key}: {} plugins, {} artifacts{}", state.plugins.as_ref().map_or(0, |p| p.iter().map(|p| p.panes.len()).sum()), state.artifacts.as_ref().map_or(0, Vec::len), state.error.as_deref().map(|e| format!(", error {e}")).unwrap_or_default());
    }

    /// The picker page of empty pane `leaf`; `shown` while it is the page on screen, so its field
    /// takes the keyboard.
    pub(crate) fn picker_page(&mut self, server: usize, leaf: &Leaf, shown: bool, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let key = plugin_key(server, &leaf.id);
        if shown && !self.pickers.get(&key).is_some_and(|p| p.asked) {
            self.list_picker(server, &leaf.id);
        }
        let field = self.picker_field(server, &leaf.id, shown, window, cx);
        let query = field.read(cx).value().trim().to_owned();
        let agents = self.remotes.get(server).map(|r| r.agents.clone()).unwrap_or_default();
        let buttons = phone_buttons(&agents);
        let state = &self.pickers[&key];
        let (plugins, artifacts) = phone_listed(state.plugins.as_deref().unwrap_or_default(), state.artifacts.as_deref().unwrap_or_default());
        let items: Vec<Item> = buttons.iter().filter(|(_, found)| *found).map(|(i, _)| i.clone()).chain(plugins.iter().cloned()).chain(artifacts.iter().cloned()).collect();
        let typing = !query.is_empty();
        let hits = pane_picker::rank(&items, &query);
        let up = self.remotes.get(server).is_some_and(|r| r.up);

        let list = if typing && hits.is_empty() {
            div().id("picker no match").flex_1().min_h_0().flex().flex_col().justify_end().items_center().pb(px(24.)).gap(px(4.))
                .child(div().text_color(rgb(racks::TEXT_PRIMARY)).child(pane_picker::no_match(&query)))
                .child(div().text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(pane_picker::ESCAPE_HINT))
        } else {
            let mut column = div().flex().flex_col();
            if typing {
                let best = hits.first().map(|h| h.item.id.clone());
                column = column.child(self.picker_rows(server, &leaf.id, hits.into_iter().rev().collect(), best.as_deref(), cx));
            } else {
                // The first group and the first item of each sit nearest the thumb.
                for (title, group) in [("Artifacts", &artifacts), ("Plugin panes", &plugins)] {
                    if group.is_empty() {
                        continue;
                    }
                    column = column
                        .child(div().px(px(14.)).pt(px(28.)).pb(px(10.)).text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_SECONDARY)).child(title))
                        .child(self.picker_rows(server, &leaf.id, group.iter().rev().map(|item| Hit { item: item.clone(), score: 0., name_match: vec![], title_match: vec![] }).collect(), None, cx));
                }
                let state = &self.pickers[&key];
                if let Some(error) = &state.error {
                    let (pane, s) = (leaf.id.clone(), server);
                    column = column.child(
                        div().p(px(16.)).flex().flex_col().items_center().gap(px(8.))
                            .child(div().text_size(px(13.)).text_color(rgb(racks::STOPPED)).child(format!("Couldn’t list artifacts: {error}")))
                            .child(div().id("picker retry").text_color(rgb(racks::ACCENT)).child("Try Again").on_click(cx.listener(move |this, _, _, cx| {
                                log::info!("wheel-ios: picker {pane}: try again");
                                this.list_picker(s, &pane);
                                cx.notify();
                            }))),
                    );
                } else if state.artifacts.is_none() {
                    column = column.child(div().p(px(16.)).flex().justify_center().child(div().size(px(18.)).child(wheel_views::status::drawn_arc(racks::TEXT_SECONDARY))));
                }
            }
            div().id(gpui::ElementId::Name(format!("picker list {}", leaf.id).into())).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().justify_end().child(column)
        };

        let mut row = div().h(px(BUTTONS_H)).flex().flex_row().gap(px(GAP));
        for (item, found) in buttons {
            let (pane, open) = (leaf.id.clone(), item.clone());
            row = row.child(
                div().id(gpui::ElementId::Name(format!("picker button {}", item.id).into())).flex_1().min_w_0().h_full().rounded(px(RADIUS))
                    .bg(rgb(racks::SURFACE_CONTROL)).border(px(1.)).border_color(rgb(racks::LINE_HAIRLINE))
                    .flex().flex_col().items_center().justify_center().gap(px(8.))
                    .child(self.tile_source().div(item.tile(), 26., 7., 11., cx))
                    .child(div().text_size(px(12.)).text_color(rgb(racks::TEXT_PRIMARY)).truncate().child(item.name.clone()))
                    .when(!found || !up, |d| d.opacity(0.4))
                    .when(found && up, |d| d.on_click(cx.listener(move |this, _, _, cx| this.picker_open(server, &pane, &open, cx)))),
            );
        }

        let dir = self.remotes.get(server).and_then(|r| r.layout.spaces.iter().find_map(|s| s.pane_dir(&leaf.id))).filter(|d| !d.is_empty()).unwrap_or("~").to_owned();
        let sets_dir = up && self.remotes.get(server).is_some_and(|r| r.offer.as_ref().is_some_and(|o| o.has("pane_set_dir")));
        let pane = leaf.id.clone();
        let (parent, name) = match dir.rsplit_once('/') {
            Some(("", name)) if !name.is_empty() => ("/".to_owned(), name.to_owned()),
            Some((parent, name)) if !name.is_empty() => (parent.to_owned(), name.to_owned()),
            _ => (String::new(), dir.clone()),
        };
        let folder = div().id("picker folder").w_full().min_h(px(FOLDER_H)).px(px(14.)).rounded(px(RADIUS)).bg(rgb(racks::SURFACE_CONTROL)).flex().items_center().gap(px(12.))
            .child(self.symbol("folder", 18., racks::TEXT_SECONDARY))
            .child(
                div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).text_color(rgb(racks::TEXT_PRIMARY)).child(name))
                    .when(!parent.is_empty(), |d| d.child(div().truncate().text_size(px(12.)).text_color(rgb(racks::TEXT_SECONDARY)).child(parent))),
            )
            .child(self.symbol("chevron.up.chevron.down", 13., racks::TEXT_SECONDARY))
            .when(!sets_dir, |d| d.opacity(0.4))
            .when(sets_dir, |d| d.on_click(cx.listener(move |this, _, window, cx| {
                log::info!("wheel-ios: picker {pane}: choose a folder");
                this.open_folders(server, &pane, window, cx);
            })));

        let focused = field.read(cx).focus_handle(cx).is_focused(window);
        let count = pane_picker::count(&query, if typing { pane_picker::rank(&items, &query).len() } else { items.len() }, items.len(), "Terminal");
        let field_row = div().h(px(FIELD_H)).px(px(14.)).rounded(px(RADIUS)).bg(rgb(racks::SURFACE_CONTROL)).border(px(1.))
            .border_color(rgb(if focused { racks::ACCENT } else { racks::LINE_DIVIDER }))
            .flex().flex_row().items_center().gap(px(8.))
            .child(div().flex_1().min_w_0().child(Input::new(&field).appearance(false)))
            .child(div().text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(count.replace('↩', "↩\u{FE0E}")));
        if shown {
            field.update(cx, |state, cx| {
                let placeholder = format!("Search {}", items.len());
                state.set_placeholder(placeholder, window, cx);
            });
        }

        div().size_full().px(px(SIDE)).pb(px(GAP)).flex().flex_col().gap(px(GAP)).bg(rgb(racks::BG_PANE))
            .child(list)
            .child(row)
            .child(folder)
            .child(field_row)
    }

    /// One card of rows, the last nearest the buttons; `best` is the row Return opens.
    fn picker_rows(&self, server: usize, pane: &str, hits: Vec<Hit>, best: Option<&str>, cx: &mut Context<Self>) -> gpui::Div {
        let n = hits.len();
        let mut card = div().flex().flex_col().rounded(px(RADIUS)).bg(rgb(racks::SURFACE_CARD)).overflow_hidden();
        for (i, hit) in hits.into_iter().enumerate() {
            let is_best = best == Some(hit.item.id.as_str());
            let (p, open) = (pane.to_owned(), hit.item.clone());
            let name = lit(&hit.item.name, &hit.name_match);
            card = card.child(
                div().id(gpui::ElementId::Name(format!("picker row {}", hit.item.id).into())).min_h(px(ROW_H)).px(px(14.)).py(px(4.))
                    .flex().flex_row().items_center().gap(px(14.)).relative()
                    // The hairline starts under the name, past the tile.
                    .when(i > 0, |d| d.child(div().absolute().top_0().right_0().left(px(14. + ROW_TILE + 14.)).h(px(1.)).bg(rgb(racks::LINE_HAIRLINE))))
                    .when(is_best, |d| d.border(px(1.)).border_color(rgb(racks::ACCENT)).when(n == 1, |d| d.rounded(px(RADIUS))))
                    .child(self.tile_source().div(hit.item.tile(), ROW_TILE, 8., 14., cx))
                    .child(
                        div().flex_1().min_w_0().flex().flex_col()
                            .child(div().truncate().text_color(rgb(racks::TEXT_PRIMARY)).child(name))
                            .when(hit.item.has_title(), |d| d.child(div().truncate().text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(lit(&hit.item.title, &hit.title_match)))),
                    )
                    // At rest the group header says the kind; a ranked list has no headers.
                    .when(best.is_some(), |d| d.child(div().text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(hit.item.kind.word())))
                    .child(div().w(px(14.)).text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(if is_best { "↩\u{FE0E}" } else { "" }))
                    .on_click(cx.listener(move |this, _, _, cx| this.picker_open(server, &p, &open, cx))),
            );
        }
        card
    }

    /// The pane's field, made the first time its page draws; a page on screen takes the keyboard.
    fn picker_field(&mut self, server: usize, pane: &str, shown: bool, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let key = plugin_key(server, pane);
        if let Some(field) = self.pickers.get(&key).and_then(|p| p.field.clone()) {
            return field;
        }
        let field = cx.new(|cx| InputState::new(window, cx));
        let p = pane.to_owned();
        cx.subscribe_in(&field, window, move |this, field, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } => this.picker_return(server, &p, field.read(cx).value().trim().to_owned(), cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        if shown {
            let field = field.clone();
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(crate::FOCUS_SETTLE).await;
                // A sheet opened meanwhile keeps the keyboard down.
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.sheet.is_none() {
                        field.update(cx, |state, cx| state.focus(window, cx));
                    }
                });
            })
            .detach();
        }
        self.pickers.entry(key).or_default().field = Some(field.clone());
        field
    }

    /// Return: what the count says it opens (Terminal at rest, the best row while typing); with no
    /// match it does nothing.
    fn picker_return(&mut self, server: usize, pane: &str, query: String, cx: &mut Context<Self>) {
        let state = self.pickers.get(&plugin_key(server, pane));
        let agents = self.remotes.get(server).map(|r| r.agents.clone()).unwrap_or_default();
        let (plugins, artifacts) = phone_listed(state.and_then(|s| s.plugins.as_deref()).unwrap_or_default(), state.and_then(|s| s.artifacts.as_deref()).unwrap_or_default());
        let buttons = phone_buttons(&agents);
        let item = if query.is_empty() {
            buttons.into_iter().next().map(|(i, _)| i)
        } else {
            let items: Vec<Item> = buttons.into_iter().filter(|(_, f)| *f).map(|(i, _)| i).chain(plugins).chain(artifacts).collect();
            pane_picker::rank(&items, &query).into_iter().next().map(|h| h.item)
        };
        if let Some(item) = item {
            self.picker_open(server, pane, &item, cx);
        }
    }

    /// Open `item` in empty pane `pane`: Terminal sets the kind, Browser asks for an address
    /// first, an agent starts, a plugin pane or an artifact shows.
    pub(crate) fn picker_open(&mut self, server: usize, pane: &str, item: &Item, cx: &mut Context<Self>) {
        log::info!("wheel-ios: picker {pane}: open {}", item.id);
        let req = self.req();
        let pane_id = pane.to_owned();
        let message = match item.kind {
            Kind::Terminal => ClientMsg::PaneSetKind { req: Some(req), pane: pane_id, kind: NewPaneKind::Terminal, artifact: None, scope: None, url: None, home: None, plugin: None, files: None },
            Kind::Files => ClientMsg::PaneSetKind { req: Some(req), pane: pane_id, kind: NewPaneKind::Files, artifact: None, scope: None, url: None, home: None, plugin: None, files: None },
            Kind::Settings => ClientMsg::PaneSetKind { req: Some(req), pane: pane_id, kind: NewPaneKind::Settings, artifact: None, scope: None, url: None, home: None, plugin: None, files: None },
            Kind::Browser => {
                return native::alert(&format!("confirm:{server}:{pane}"), "Open a page", "", false, Some(native::Field { placeholder: "Address", text: "", url: true }), &[AlertButton { id: "kind-browser", title: "Open", style: 0 }, AlertButton { id: "cancel", title: "Cancel", style: 1 }]);
            }
            Kind::Bookmark => ClientMsg::PaneSetKind { req: Some(req), pane: pane_id, kind: NewPaneKind::Browser, artifact: None, scope: None, url: item.url().map(str::to_owned), home: None, plugin: None, files: None },
            Kind::Agent => ClientMsg::PaneStart { req: Some(req), pane: pane_id, kind: StartKind::Agent, message: None, agent: item.agent().map(str::to_owned), model: None, permission_mode: None, sandbox: None, dir: None },
            Kind::Plugin => {
                let Some((plugin, plugin_pane)) = item.id.trim_start_matches("plugin:").split_once('/') else { return };
                ClientMsg::PaneSetKind { req: Some(req), pane: pane_id, kind: NewPaneKind::Plugin, artifact: None, scope: None, url: None, home: None, plugin: Some(PluginPaneRef { plugin: plugin.to_owned(), pane: plugin_pane.to_owned() }), files: None }
            }
            Kind::Artifact => {
                let state = self.pickers.get(&plugin_key(server, pane));
                let Some(info) = state.and_then(|s| s.artifacts.as_ref()).and_then(|a| a.iter().find(|a| pane_picker::artifact_id(a) == item.id)) else { return };
                ClientMsg::PaneSetKind { req: Some(req), pane: pane_id, kind: NewPaneKind::Web, artifact: Some(info.name.clone()), scope: Some(info.scope), url: None, home: None, plugin: None, files: None }
            }
        };
        if let Some(remote) = self.remotes.get(server) {
            self.menu_reqs.insert(req);
            remote.send(&message);
        }
        cx.notify();
    }
}

/// `text` with the characters at `offsets` in the accent colour; the rest keeps its element's colour.
fn lit(text: &str, offsets: &[usize]) -> StyledText {
    let accent = HighlightStyle { color: Some(rgb(racks::ACCENT).into()), ..Default::default() };
    StyledText::new(text.to_owned()).with_highlights(pane_picker::byte_ranges(text, offsets).into_iter().map(|r| (r, accent)))
}

/// The phone's buttons: Terminal, every agent and Browser.
fn phone_buttons(agents: &[wheel_proto::AgentInfo]) -> Vec<(Item, bool)> {
    pane_picker::builtins(agents).into_iter().filter(|(i, _)| i.kind != Kind::Files).collect()
}

/// The phone's list is flat, so a grouped pane shows its title as its plugin wrote it.
fn phone_listed(plugins: &[wheel_proto::PluginInfo], artifacts: &[wheel_proto::ArtifactInfo]) -> (Vec<Item>, Vec<Item>) {
    let (groups, artifacts) = pane_picker::listed(plugins, artifacts);
    let panes = groups.into_iter().flat_map(|g| g.items).map(|mut item| {
        if !item.own.is_empty() {
            item.name = std::mem::take(&mut item.own);
            item.title = item.name.clone();
        }
        item
    }).collect();
    (panes, artifacts)
}
