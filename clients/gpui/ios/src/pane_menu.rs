//! A page's ⋯ (`apple/iOS/Sources/PaneMenu.swift`): the header's own items, then core's
//! `pane_menu::entries`, in a UIKit menu (`native.rs`). What each pick does: an ask to wheeld (the
//! layout it broadcasts back changes the screen, a refusal shows as an alert), a confirmation first
//! when it ends a shell or an agent, the browser's address alert, the pane info sheet, the panes
//! list. Also the panes list itself (`PanesList.swift`) and the pane info sheet (`PaneInfoView.swift`).
use crate::{
    app::{Phone, Route},
    native::{self, AlertButton, Picked},
    sheet::{Detent, Page, Sheet},
};
use gpui::{ClipboardItem, Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px, rgb};
use wheel_gpui_core::{
    agent_list,
    header,
    layout::Leaf,
    pane_menu::{self, Entry, Facts},
    racks,
};
use wheel_proto::{ClientMsg, ConfigKind, Dir, NewPaneKind, PaneStatus, PaneView, StartKind};

/// The menu's key for pane `pane` of server `server`: `menu:<server>:<pane>`.
pub fn menu_key(server: usize, pane: &str) -> String {
    format!("menu:{server}:{pane}")
}

/// What happens to a pane a menu split off, once wheeld makes it: it shows, and the pill's + also
/// starts it as an agent or a terminal or makes it a browser.
#[derive(Clone, Debug)]
pub enum Then {
    Show,
    Start(StartKind, Option<String>),
    Browser,
}

fn parse_key(key: &str) -> Option<(&str, usize, &str)> {
    let mut parts = key.splitn(3, ':');
    let kind = parts.next()?;
    let server = parts.next()?.parse().ok()?;
    Some((kind, server, parts.next()?))
}

impl Phone {
    /// The ⋯'s entries for `leaf`: an agent page's own (Panes, Voice mode, its mode) above the pane's.
    pub(crate) fn menu_entries(&self, server: usize, leaf: &Leaf) -> Vec<Entry> {
        let Some(remote) = self.remotes.get(server) else { return vec![] };
        let mut entries = vec![];
        let mut own = vec![Entry::action("panes", "Panes", "rectangle.on.rectangle")];
        if leaf.kind == "agent" {
            // Voice mode comes with the voice slice.
            own.push(Entry::action("voice", "Voice mode", "waveform").enabled(false));
            let chat = leaf.agent.as_deref().and_then(|a| self.chats.get(&crate::app::plugin_key(server, a)));
            if let Some(mode) = chat.and_then(|c| c.transcript.config.iter().find(|o| o.category.as_deref() == Some("mode")))
                && let ConfigKind::Select { current, choices } = &mode.kind
            {
                let picks = choices.iter().map(|c| Entry::action(&format!("mode:{}:{}", mode.id, c.value), &c.name, "").checked(&c.value == current)).collect();
                entries.push(Entry::group(own));
                entries.push(Entry { single: true, ..Entry::submenu("mode", &mode.name, "", picks) }.enabled(remote.up));
            } else {
                entries.push(Entry::group(own));
            }
        } else {
            entries.push(Entry::group(own));
        }
        let offers_push = remote.offer.as_ref().is_some_and(|o| o.has("pane_push"));
        entries.extend(pane_menu::entries(&Facts { leaf, connected: remote.up, offers_push, agents: &remote.agents, pins: false, settings: false }));
        entries
    }

    /// What a pick in a UIKit menu or alert does.
    pub(crate) fn on_picked(&mut self, picked: Picked, window: &mut Window, cx: &mut Context<Self>) {
        // The QR scanner read a pairing code.
        if picked.key == "qr" {
            if let (Some(pair), Some(code)) = (self.pair.clone(), picked.text) {
                pair.update(cx, |screen, cx| screen.pair(code, cx));
            }
            return;
        }
        let Some((kind, server, pane)) = parse_key(&picked.key) else { return };
        let pane = pane.to_owned();
        match kind {
            "menu" => self.run_item(server, &pane, &picked.id, window, cx),
            "new" => self.new_pane(server, &pane, &picked.id),
            "session" | "server" => self.overview_picked(kind, server, &picked.id, cx),
            "space" => self.space_action(server, &pane, &picked.id),
            "rename-space" if picked.id == "rename" => self.space_op(server, &pane, "rename", picked.text.as_deref()),
            "close-space" if picked.id == "close" => self.space_op(server, &pane, "close", None),
            "files" => self.files_picked(server, &pane, &picked.id, window, cx),
            "gearset" | "forget" => self.gear_picked(kind, server, &pane, &picked.id),
            "host" => match picked.id.as_str() {
                "add-host" => self.open_pairing(true, window, cx),
                "settings" => self.open_gear(Some(server), cx),
                "forget" => self.ask_forget(server),
                "new-session" => native::alert(&format!("new-session:{server}:-"), "New session", "", false, Some(native::Field { placeholder: "Name", text: "", url: false }), &[
                    AlertButton { id: "create", title: "Create", style: 0 },
                    AlertButton { id: "cancel", title: "Cancel", style: 1 },
                ]),
                _ => {}
            },
            "new-session" if picked.id == "create" => self.new_session(server, picked.text.as_deref()),
            // A confirmed close or kind change, or the browser's address.
            "confirm" if picked.id != "cancel" => self.ask(server, &pane, &picked.id, picked.text.as_deref()),
            _ => {}
        }
        cx.notify();
    }

    /// Run menu item `id` on `pane`, asking first when it ends a shell or an agent.
    pub(crate) fn run_item(&mut self, server: usize, pane: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("wheel-ios: menu item {id} on {pane}");
        if self.browser_item(server, pane, id, cx) {
            return;
        }
        let Some(leaf) = self.remotes.get(server).and_then(|r| r.layout.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane).cloned()) else { return };
        let confirm = format!("confirm:{server}:{pane}");
        let ends = pane_menu::ends_text(&leaf);
        match id {
            "panes" => self.panes_open = true,
            // A check's hook: `overview` opens the session overview over the pane's space.
            "overview" => {
                if let Some(space) = self.remotes.get(server).and_then(|r| r.layout.spaces.iter().find(|s| s.all().any(|l| l.id == pane))).map(|s| s.id.clone()) {
                    self.open_overview(server, &space, cx);
                }
            }
            new if new.starts_with("new-") => self.new_pane(server, pane, new),
            // Checks' hooks on an empty pane: `folder` or `folder:<path>` opens the folder sheet (browsed
            // into that folder), `pick:<query>` types into the picker's field.
            folder if folder == "folder" || folder.starts_with("folder:") => {
                self.open_folders(server, pane, window, cx);
                if let (Some(path), Some(crate::sheet::Sheet::Folder { path: browsed, .. })) = (folder.strip_prefix("folder:"), &mut self.sheet) {
                    browsed.push(path.to_owned());
                }
            }
            // Checks' hooks on a Files pane's open file: `files-type:<text>` types at its end, `files-save` saves.
            hook if hook.starts_with("files-type:") || hook == "files-save" => self.files_hook(server, pane, hook, window, cx),
            // A check's hook on a Files pane: `open:<path>` opens a file, `expand:<path>` a folder.
            open if open.starts_with("open:") || open.starts_with("expand:") => {
                let (how, path) = open.split_once(':').expect("checked");
                self.files_tap(&crate::app::plugin_key(server, pane), path, how == "expand", cx);
            }
            // A check's hook on an agent pane: `link:<address>` is a tap on that link in its chat.
            link if link.starts_with("link:") => {
                let place = leaf.agent.as_deref().and_then(|agent| self.chat_place(&crate::app::plugin_key(server, agent)));
                match place {
                    Some(place) => self.open_link(&place, &link["link:".len()..], cx),
                    None => log::info!("wheel-ios: {pane} holds no chat"),
                }
            }
            pick if pick.starts_with("pick:") => {
                let query = pick["pick:".len()..].to_owned();
                if let Some(field) = self.pickers.get(&crate::app::plugin_key(server, pane)).and_then(|p| p.field.clone()) {
                    field.update(cx, |state, cx| state.set_value(query, window, cx));
                }
            }
            // A check's hook (`WHEEL_IOS_MENU=tray` or `tray:<pane>`): the tray page, a backgrounded pane open in it.
            tray if tray == "tray" || tray.starts_with("tray:") => {
                let Some(space) = self.remotes.get(server).and_then(|r| r.layout.spaces.iter().find(|s| s.shown().any(|l| l.id == pane))) else { return };
                let (space, page) = (space.id.clone(), Phone::pages(space).len());
                self.show(Route::Space { server, space, page }, cx);
                self.tray_open = tray.strip_prefix("tray:").map(str::to_owned);
                self.report_view();
                self.sync_plugins();
                self.sync_agents();
            }
            "info" => {
                let req = self.req();
                if let Some(remote) = self.remotes.get_mut(server) {
                    remote.pane_info.remove(pane);
                    remote.send(&ClientMsg::PaneInfo { req: Some(req), pane: pane.to_owned() });
                }
                self.open_sheet(Sheet::PaneInfo { server, pane: pane.to_owned() }, cx);
            }
            "close" if pane_menu::ends_something(&leaf) => native::alert(&confirm, "Close this pane?", ends, true, None, &[AlertButton { id: "close", title: "Close Pane", style: 2 }, AlertButton { id: "cancel", title: "Cancel", style: 1 }]),
            "kind-browser" => native::alert(&confirm, "Open a page", "", false, Some(native::Field { placeholder: "Address", text: "", url: true }), &[AlertButton { id: "kind-browser", title: "Open", style: 0 }, AlertButton { id: "cancel", title: "Cancel", style: 1 }]),
            kind if kind.starts_with("kind-") && pane_menu::ends_something(&leaf) => {
                native::alert(&confirm, "Change this pane?", ends, true, None, &[AlertButton { id: kind, title: "Change Kind", style: 2 }, AlertButton { id: "cancel", title: "Cancel", style: 1 }]);
            }
            other => self.ask(server, pane, other, None),
        }
    }

    /// Send what item `id` asks of wheeld for `pane`; `text` is the browser's address.
    fn ask(&mut self, server: usize, pane: &str, id: &str, text: Option<&str>) {
        let req = self.req();
        let pane = pane.to_owned();
        let (item, arg) = id.split_once(':').map_or((id, None), |(a, b)| (a, Some(b)));
        let message = match item {
            "split-right" | "split-down" => {
                self.made.insert(req, (server, Then::Show));
                ClientMsg::PaneSplit { req: Some(req), pane, dir: Some(if item == "split-right" { Dir::Right } else { Dir::Down }), focus: false, site: None }
            }
            "close" => ClientMsg::PaneClose { req: Some(req), pane, force: false },
            "push-on" | "push-off" => ClientMsg::PanePush { req: Some(req), pane, on: item == "push-on" },
            "view-chat" => ClientMsg::PaneView { req: Some(req), pane, to: Some(PaneView::Agent) },
            "view-terminal" => ClientMsg::PaneView { req: Some(req), pane, to: Some(PaneView::Terminal) },
            "kind-empty" | "kind-terminal" | "kind-browser" => {
                let kind = match item {
                    "kind-empty" => NewPaneKind::Empty,
                    "kind-terminal" => NewPaneKind::Terminal,
                    _ => NewPaneKind::Browser,
                };
                let url = text.map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
                ClientMsg::PaneSetKind { req: Some(req), pane, kind, artifact: None, scope: None, url, home: None, plugin: None, files: None }
            }
            "kind-agent" => ClientMsg::PaneStart { req: Some(req), pane, kind: StartKind::Agent, message: None, agent: arg.map(str::to_owned), model: None, permission_mode: None, sandbox: None, dir: None },
            "mode" => {
                let Some((config, value)) = arg.and_then(|a| a.split_once(':')) else { return };
                let Some(agent) = self.remotes.get(server).and_then(|r| r.layout.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane)).and_then(|l| l.agent.clone()) else { return };
                ClientMsg::AgentConfigSet { req: Some(req), agent, config: config.to_owned(), value: value.to_owned() }
            }
            _ => {
                log::info!("wheel-ios: menu: {id} is not on the phone yet");
                return;
            }
        };
        if let Some(remote) = self.remotes.get(server) {
            log::info!("wheel-ios: pane op {item} on {}", remote.name());
            self.menu_reqs.insert(req);
            remote.send(&message);
        }
    }

    /// A pane beside `beside` from the pill's +, shown once made and started as `id` says.
    fn new_pane(&mut self, server: usize, beside: &str, id: &str) {
        let then = match id.split_once(':') {
            Some(("new-agent", agent)) => Then::Start(StartKind::Agent, Some(agent.to_owned())),
            _ if id == "new-terminal" => Then::Start(StartKind::Terminal, None),
            _ if id == "new-browser" => Then::Browser,
            _ => Then::Show,
        };
        log::info!("wheel-ios: new pane beside {beside}: {then:?}");
        let req = self.req();
        if let Some(remote) = self.remotes.get(server) {
            self.menu_reqs.insert(req);
            self.made.insert(req, (server, then));
            remote.send(&ClientMsg::PaneSplit { req: Some(req), pane: beside.to_owned(), dir: Some(Dir::Right), focus: false, site: None });
        }
    }

    /// Pane `id` was made for a menu: start it as `then` says, and show it once the layout lists it.
    pub(crate) fn made_pane(&mut self, server: usize, id: &str, then: Then) {
        log::info!("wheel-ios: made {id}: {then:?}");
        let req = self.req();
        let pane = id.to_owned();
        let message = match then {
            Then::Show => None,
            Then::Start(kind, agent) => Some(ClientMsg::PaneStart { req: Some(req), pane, kind, message: None, agent, model: None, permission_mode: None, sandbox: None, dir: None }),
            Then::Browser => Some(ClientMsg::PaneSetKind { req: Some(req), pane, kind: NewPaneKind::Browser, artifact: None, scope: None, url: None, home: None, plugin: None, files: None }),
        };
        if let (Some(message), Some(remote)) = (message, self.remotes.get(server)) {
            self.menu_reqs.insert(req);
            remote.send(&message);
        }
        self.start = crate::app::Start { space: None, pane: Some(id.to_owned()) };
    }

    /// The header's ⋯: the menu's entries go to its UIKit button, laid over this element as it paints.
    pub(crate) fn menu_button(&self, server: usize, leaf: &Leaf, size: (f32, f32)) -> gpui::Div {
        let entries = self.menu_entries(server, leaf);
        self.native_menu(&menu_key(server, &leaf.id), "Pane menu", entries, true, size)
            .child(self.symbol("ellipsis", 15., racks::TEXT_PRIMARY))
    }

    /// An element `size` points that opens a UIKit menu of `entries` under a finger; the caller
    /// adds what it draws. Off (`on` false, or under a sheet), a tap reaches no menu.
    pub(crate) fn native_menu(&self, key: &str, label: &str, entries: Vec<Entry>, on: bool, size: (f32, f32)) -> gpui::Div {
        // A sheet over the screen covers the element; its button stays off so no tap reaches it.
        Self::menu_el(key, label, entries, on && self.sheet.is_none(), size)
    }

    /// `native_menu` for an element drawn in the open sheet, which nothing covers.
    pub(crate) fn sheet_menu(&self, key: &str, label: &str, entries: Vec<Entry>, size: (f32, f32)) -> gpui::Div {
        Self::menu_el(key, label, entries, true, size)
    }

    fn menu_el(key: &str, label: &str, entries: Vec<Entry>, live: bool, size: (f32, f32)) -> gpui::Div {
        if live {
            native::set_menu(key, label, entries);
        }
        let key = key.to_owned();
        div()
            .relative()
            .flex_none()
            .w(px(size.0))
            .h(px(size.1))
            .flex()
            .items_center()
            .justify_center()
            .when(live, |d| {
                d.child(
                    gpui::canvas(|_, _, _| (), move |bounds, _, _, _| {
                        native::place(&key, bounds.origin.x.as_f32(), bounds.origin.y.as_f32(), bounds.size.width.as_f32(), bounds.size.height.as_f32());
                    })
                    .absolute()
                    .inset_0(),
                )
            })
    }

    /// What lays long-press menu `key` (`entries`) over the element it is a child of; holding a
    /// finger there opens it, while taps and pans still reach the element.
    pub(crate) fn context_menu(&self, key: &str, label: &str, entries: Vec<Entry>) -> impl gpui::IntoElement + use<> {
        let live = self.sheet.is_none();
        if live {
            native::set_context_menu(key, label, entries);
        }
        let key = key.to_owned();
        gpui::canvas(|_, _, _| (), move |bounds, _, _, _| {
            if live {
                native::place(&key, bounds.origin.x.as_f32(), bounds.origin.y.as_f32(), bounds.size.width.as_f32(), bounds.size.height.as_f32());
            }
        })
        .absolute()
        .inset_0()
    }

    /// Pane info: each field's label, value (mono, selectable) and hint, with a copy button.
    pub(crate) fn pane_info_sheet(&self, server: usize, pane: &str, cx: &mut Context<Self>) -> Page {
        let fields = self.remotes.get(server).and_then(|r| r.pane_info.get(pane));
        let mut body = div().flex().flex_col().gap(px(10.)).p(px(14.)).child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("Pane info"));
        match fields {
            None => body = body.child(div().size(px(16.)).child(wheel_views::status::drawn_arc(racks::TEXT_SECONDARY))),
            Some(fields) => {
                for (i, field) in fields.iter().enumerate() {
                    let value = field.value.clone();
                    body = body.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.))
                            .child(div().flex_none().min_w(px(84.)).text_size(px(17.)).text_color(rgb(racks::TEXT_SECONDARY)).child(field.label.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(div().text_size(px(16.)).font_family(wheel_views::chat::MONO).child(field.value.clone()))
                                    .children(field.hint.clone().map(|h| div().text_size(px(12.)).text_color(rgb(racks::TEXT_TERTIARY)).child(h))),
                            )
                            .child(
                                div()
                                    .id(gpui::ElementId::Name(format!("info-copy-{i}").into()))
                                    .flex_none()
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .tooltip(wheel_plugin_view::tooltip::tip(&format!("Copy {}", field.label)))
                                    .child(self.symbol("doc.on.doc", 15., racks::ACCENT))
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))),
                            ),
                    );
                }
            }
        }
        let _ = cx;
        (String::new(), false, Detent::Medium, body.into_any_element())
    }

    /// The panes list in place of the pages: PANES, each page with its tile, name and detail, a
    /// check on the shown one and an orange dot on a waiting one; then AGENTS, the space's agents
    /// most in need first, the backgrounded ones behind "Show <n> backgrounded".
    pub(crate) fn panes_list(&mut self, server: usize, space_id: &str, page: usize, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let Some(space) = self.remotes.get(server).and_then(|r| r.space(space_id)) else { return div().id("panes-list") };
        let pages = Phone::pages(space);
        let rows = agent_list::rows([space]);
        let mut list = div().flex().flex_col().rounded(px(12.)).bg(rgb(racks::SURFACE_CARD));
        for (i, leaf) in pages.iter().enumerate() {
            let waiting = matches!(leaf.status, Some(PaneStatus::NeedsYou { .. }));
            let space = space_id.to_owned();
            list = list.when(i > 0, |d| d.child(div().ml(px(52.)).h(px(1.)).bg(rgb(racks::LINE_SEPARATOR)))).child(
                div()
                    .id(gpui::ElementId::Name(format!("pane-row-{}", leaf.id).into()))
                    .min_h(px(56.))
                    .px(px(16.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .child(self.tile_source().div(header::tile(leaf), 24., 6., 10., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().truncate().text_size(px(17.)).child(crate::space::pane_name(leaf)))
                            .child(div().truncate().text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(detail(leaf))),
                    )
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(rgb(racks::NEEDS_YOU)).when(!waiting, |d| d.opacity(0.)))
                    .child(div().flex_none().when(i != page, |d| d.opacity(0.)).child(self.symbol("checkmark", 16., racks::ACCENT)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        log::info!("wheel-ios: panes list: open page {i}");
                        this.panes_open = false;
                        this.show(Route::Space { server, space: space.clone(), page: i }, cx);
                    })),
            );
        }
        let heading = |title: &str| div().px(px(16.)).pt(px(8.)).pb(px(6.)).text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(title.to_uppercase());
        let mut agents = div().flex().flex_col().gap(px(10.));
        if rows.is_empty() {
            agents = agents.child(div().w_full().py(px(16.)).flex().justify_center().text_size(px(15.)).text_color(rgb(racks::TEXT_SECONDARY)).child("No agents in this space"));
        }
        let all = self.show_backgrounded;
        for row in rows.iter().filter(|r| all || !r.backgrounded) {
            agents = agents.child(self.agent_tile(server, row, true, cx));
        }
        let hidden = rows.iter().filter(|r| r.backgrounded).count();
        if hidden > 0 {
            agents = agents.child(
                div()
                    .id("backgrounded-toggle")
                    .w_full()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(15.))
                    .text_color(rgb(racks::ACCENT))
                    .child(format!("{} {hidden} backgrounded", if all { "Hide" } else { "Show" }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_backgrounded = !this.show_backgrounded;
                        log::info!("wheel-ios: panes list: backgrounded {}", if this.show_backgrounded { "shown" } else { "hidden" });
                        cx.notify();
                    })),
            );
        }
        div()
            .id("panes-list")
            .size_full()
            .overflow_y_scroll()
            .px(px(16.))
            .pb(px(16.))
            .child(heading("Panes"))
            .child(list)
            .child(heading("Agents").mt(px(14.)))
            .child(agents)
    }
}

/// The line under a pane's name: a browser's page, an agent's state, an artifact's scope, a shell's kind.
fn detail(leaf: &Leaf) -> String {
    match leaf.kind.as_str() {
        "browser" => leaf.url.clone().unwrap_or_default(),
        "agent" => leaf.status.as_ref().map_or_else(|| "idle".to_owned(), |s| wheel_gpui_core::status::label(s).to_lowercase()),
        "terminal" if leaf.harness.is_some() => leaf.status.as_ref().map_or_else(|| "idle".to_owned(), |s| wheel_gpui_core::status::label(s).to_lowercase()),
        "terminal" => "shell".into(),
        "web" => format!("{} artifact", leaf.scope.as_deref().unwrap_or("project")),
        "empty" => "empty".into(),
        other => other.to_owned(),
    }
}
