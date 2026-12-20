//! Home's gear: the machines this phone keeps, in the order home lists them, and each machine's
//! page: its status, its name, its settings and its projects' settings, all kept on that machine,
//! and Forget. The host ⋯ › Settings on home opens the same page. Each field writes the machine's
//! or the project's `wheel.toml` through wheeld (`setting_set`), as the Mac's Settings window does.
use crate::app::Phone;
use crate::sheet::{Detent, Page, Sheet};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::input::{Input, InputEvent, InputState};
use std::collections::HashMap;
use wheel_gpui_core::pane_menu::Entry;
use wheel_gpui_core::racks;
use wheel_gpui_core::settings::{self, Field, Layer};
use wheel_proto::{ClientMsg, ServerMsg, SettingInfo};

/// A page the gear's stack pushes over its list of machines.
#[derive(Clone, Debug, PartialEq)]
pub enum Gear {
    /// Server `0`'s page.
    Machine(usize),
    /// One section of the machine's own settings, by its name.
    Section(usize, String),
    /// One project's `wheel.toml`: space `1`.
    Project(usize, String),
    /// The appearance pickers over the machine's file, or the project's with a space.
    Appearance(usize, Option<String>),
    /// The machine's name (`server.name`).
    Rename(usize),
}

/// What the gear has read and is waiting on.
#[derive(Default)]
pub struct GearState {
    /// Each settings list wheeld sent, by server and space (none: the machine's own).
    lists: HashMap<(usize, Option<String>), Vec<SettingInfo>>,
    /// `setting_set` requests by id: the server and the field written.
    asks: HashMap<u64, (usize, Field)>,
    /// What wheeld refused for a field, until a write to it is taken.
    refusals: HashMap<(usize, Field), String>,
    /// Each field's input, and the stored value it last showed.
    fields: HashMap<String, (Entity<InputState>, String)>,
    /// The machines list shows its move buttons.
    pub reordering: bool,
}

/// The longest machine name wheeld takes, in Unicode scalars.
const NAME_MOST: usize = 80;
/// The form's sides, its sections' corners, a row's height and the gap above a section.
const SIDE: f32 = 16.;
const RADIUS: f32 = 12.;
const ROW: f32 = 46.;
const GAP: f32 = 22.;

impl Phone {
    /// The gear's sheet: its list of machines, or the page on top of its stack.
    pub(crate) fn gear_sheet(&mut self, stack: &[Gear], window: &mut Window, cx: &mut Context<Self>) -> Option<Page> {
        let Some(top) = stack.last() else { return Some(("Settings".into(), false, Detent::Large, self.machines_page(cx).into_any_element())) };
        let server = match top {
            Gear::Machine(s) | Gear::Section(s, _) | Gear::Project(s, _) | Gear::Appearance(s, _) | Gear::Rename(s) => *s,
        };
        let remote = self.remotes.get(server).filter(|r| !r.forgotten)?;
        let name = remote.name().to_owned();
        let (title, body) = match top.clone() {
            Gear::Machine(_) => (name, self.machine_page(server, cx)),
            Gear::Section(_, section) => (section.clone(), self.section_page(server, &section, window, cx)),
            Gear::Project(_, space) => (remote.space(&space).map_or(space.clone(), |s| s.name.clone()), self.project_page(server, &space, window, cx)),
            Gear::Appearance(_, space) => ("Appearance".into(), self.appearance_page(server, space.as_deref())),
            Gear::Rename(_) => ("Name".into(), self.rename_page(server, window, cx)),
        };
        Some((title, true, Detent::Large, body.into_any_element()))
    }

    /// Open the gear, on the machine page of `server` when one is named.
    pub(crate) fn open_gear(&mut self, server: Option<usize>, cx: &mut Context<Self>) {
        let stack: Vec<Gear> = server.into_iter().map(Gear::Machine).collect();
        if let Some(server) = server {
            self.ask_list(server, None);
        }
        self.gear.reordering = false;
        self.open_sheet(Sheet::Gear { stack }, cx);
    }

    /// Push `page` on the gear's stack, asking wheeld for the list it shows.
    fn push_gear(&mut self, page: Gear) {
        match &page {
            Gear::Machine(s) => self.ask_list(*s, None),
            Gear::Project(s, space) => self.ask_list(*s, Some(space.clone())),
            _ => {}
        }
        log::info!("wheel-ios: gear {page:?}");
        if let Some(Sheet::Gear { stack }) = &mut self.sheet {
            stack.push(page);
        }
    }

    /// ‹ on a gear page.
    pub(crate) fn gear_back(&mut self) {
        if let Some(Sheet::Gear { stack }) = &mut self.sheet {
            stack.pop();
        }
    }

    fn ask_list(&mut self, server: usize, space: Option<String>) {
        let req = self.req();
        if let Some(remote) = self.remotes.get(server) {
            remote.send(&ClientMsg::SettingsLs { req: Some(req), space });
        }
    }

    /// wheeld's settings lists and its answers to the gear's writes. Returns whether `message`
    /// was only the gear's (an answer to a write it made); a settings list goes on to the terminals.
    pub(crate) fn on_gear_message(&mut self, server: usize, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::Settings { req, space, settings } => {
                // A rename shows at once: a changed `server.name` is the machine's name, and one
                // cleared leaves the saved label until the next status says the hostname.
                let name = |list: &[SettingInfo]| list.iter().find(|s| s.key == "server.name").map(|s| s.value.clone());
                if space.is_none()
                    && let Some(before) = self.gear.lists.get(&(server, None)).and_then(|l| name(l))
                    && let Some(now) = name(settings).filter(|now| *now != before)
                {
                    self.remotes[server].host_name = Some(now).filter(|n| !n.is_empty());
                }
                self.gear.lists.insert((server, space.clone()), settings.clone());
                if let Some((_, field)) = req.and_then(|r| self.gear.asks.remove(&r)) {
                    self.gear.refusals.remove(&(server, field));
                }
                // A change another client made: every list held of this server is asked again.
                if req.is_none() {
                    let held: Vec<Option<String>> = self.gear.lists.keys().filter(|(s, sp)| *s == server && sp != space).map(|(_, sp)| sp.clone()).collect();
                    for space in held {
                        self.ask_list(server, space);
                    }
                }
                false
            }
            ServerMsg::Error { req: Some(req), message, .. } => match self.gear.asks.remove(req) {
                Some((server, field)) => {
                    log::info!("wheel-ios: setting {} refused: {message}", field.key);
                    self.gear.refusals.insert((server, field), message.clone());
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    /// Write `value` to `field` on `server`; blank removes the key from that file.
    pub(crate) fn set_setting(&mut self, server: usize, field: Field, value: &str) {
        let req = self.req();
        log::info!("wheel-ios: setting {} ({:?}) to {value:?}", field.key, field.layer);
        if let Some(remote) = self.remotes.get(server) {
            remote.send(&ClientMsg::SettingSet { req: Some(req), key: field.key.clone(), value: value.to_owned(), space: field.project.clone(), machine: field.layer == Layer::Global });
        }
        self.gear.asks.insert(req, (server, field));
    }

    /// A native pick in the gear: a setting's choice (`gearset:<server>:<layer>|<space>|<key>`),
    /// or Forget confirmed (`forget:<server>:-`).
    pub(crate) fn gear_picked(&mut self, kind: &str, server: usize, rest: &str, id: &str) {
        match kind {
            "gearset" => {
                let mut parts = rest.splitn(3, '|');
                let (layer, space, key) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
                let layer = if layer == "project" { Layer::Project } else { Layer::Global };
                self.set_setting(server, Field::new(layer, key, Some(space).filter(|s| !s.is_empty())), id);
            }
            "forget" if id == "forget" => self.forget(server),
            _ => {}
        }
    }

    /// Ask before forgetting `server`.
    pub(crate) fn ask_forget(&self, server: usize) {
        let Some(remote) = self.remotes.get(server) else { return };
        crate::native::alert(&format!("forget:{server}:-"), &format!("Forget {}?", remote.name()), "Its sessions leave home. Pair it again to bring it back.", false, None, &[
            crate::native::AlertButton { id: "forget", title: "Forget", style: 2 },
            crate::native::AlertButton { id: "cancel", title: "Cancel", style: 1 },
        ]);
    }

    /// Forget `server`: its pairing leaves the saved list and the Keychain, its link closes and
    /// home no longer lists it.
    pub(crate) fn forget(&mut self, server: usize) {
        let Some(remote) = self.remotes.get_mut(server) else { return };
        log::info!("wheel-ios: forgetting {} ({})", remote.label, remote.id);
        if let Err(e) = wheel_gpui_core::servers::remove(&wheel_gpui_core::servers::default_file(), &remote.id) {
            log::error!("wheel-ios: {} not removed from the saved list: {e:#}", remote.label);
        }
        remote.forget();
        self.order.retain(|&i| i != server);
        self.gear.lists.retain(|(s, _), _| *s != server);
        if matches!(self.route, crate::app::Route::Space { server: shown, .. } if shown == server) {
            self.route = crate::app::Route::Home;
        }
        if self.repair == Some(server) {
            self.repair = None;
        }
        // Its pages in the gear go with it.
        if let Some(Sheet::Gear { stack }) = &mut self.sheet {
            stack.clear();
        }
    }

    /// Move the machine at place `from` in home's order one place up or down, and save that order.
    fn move_machine(&mut self, from: usize, up: bool) {
        let to = if up { from.checked_sub(1) } else { Some(from + 1).filter(|&t| t < self.order.len()) };
        let Some(to) = to else { return };
        self.order.swap(from, to);
        let ids: Vec<String> = self.order.iter().map(|&i| self.remotes[i].id.clone()).collect();
        let file = wheel_gpui_core::servers::default_file();
        let saved = wheel_gpui_core::servers::read(&file).map(|mut list| {
            list.sort_by_key(|s| ids.iter().position(|id| *id == s.id).unwrap_or(usize::MAX));
            list
        });
        match saved.and_then(|list| wheel_gpui_core::servers::save(&file, &list)) {
            Ok(()) => log::info!("wheel-ios: machines in order {ids:?}"),
            Err(e) => log::error!("wheel-ios: the machines' order not saved: {e:#}"),
        }
    }

    /// The gear's first page: every machine kept, Add Machine, and the move buttons.
    fn machines_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let several = self.order.len() > 1;
        let reordering = self.gear.reordering && several;
        let mut rows: Vec<AnyElement> = vec![];
        for (place, &server) in self.order.clone().iter().enumerate() {
            let remote = &self.remotes[server];
            let mark = div().flex().flex_row().items_center().gap(px(10.)).flex_1().min_w_0()
                .child(self.symbol(remote.icon(), 18., racks::TEXT_SECONDARY))
                .child(div().truncate().child(remote.name().to_owned()))
                .child(div().size(px(8.)).rounded_full().bg(rgb(if remote.up { racks::DONE } else { racks::TEXT_TERTIARY })));
            let row = if reordering {
                let last = place + 1 == self.order.len();
                div().id(format!("machine {server}")).flex().flex_row().items_center().h(px(ROW)).px(px(SIDE)).child(mark)
                    .child(self.icon_button(&format!("up {server}"), "chevron.up", "Move up", place > 0, cx, move |this, _, _| this.move_machine(place, true)))
                    .child(self.icon_button(&format!("down {server}"), "chevron.down", "Move down", !last, cx, move |this, _, _| this.move_machine(place, false)))
            } else {
                self.nav_row(&format!("machine {server}"), mark.into_any_element(), None, true, cx, move |this, _, _| this.push_gear(Gear::Machine(server)))
            };
            rows.push(row.into_any_element());
        }
        let add = self.nav_row("add machine", div().text_color(rgb(racks::ACCENT)).child("Add Machine…").into_any_element(), None, false, cx, |this, window, cx| {
            this.close_sheet();
            this.open_pairing(true, window, cx);
        });
        rows.push(add.into_any_element());
        let reorder = several.then(|| self.icon_button("reorder machines", if reordering { "checkmark" } else { "arrow.up.arrow.down" }, if reordering { "Done" } else { "Reorder" }, true, cx, |this, _, _| this.gear.reordering = !this.gear.reordering));
        form().child(section(Some("Machines on this iPhone"), reorder.map(|b| b.into_any_element()), rows, Some("Home lists machines in this order.")))
    }

    /// One machine: its status and name, its settings, its projects, and Forget.
    fn machine_page(&mut self, server: usize, cx: &mut Context<Self>) -> gpui::Div {
        let remote = &self.remotes[server];
        let (name, up) = (remote.name().to_owned(), remote.up);
        let spaces: Vec<(String, String)> = remote.layout.spaces.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
        let status = value_row("Status", if up { "Connected" } else { "Not connected" });
        let rename = self.nav_row("machine name", label_value("Name", &name), None, up, cx, move |this, _, _| this.push_gear(Gear::Rename(server)));
        let mut page = form().child(section(None, None, vec![status.into_any_element(), rename.into_any_element()], Some(&format!("The name and settings are kept on {name}; every Mac and iPhone paired with it shows them."))));
        let mine: Vec<AnyElement> = match self.gear.lists.get(&(server, None)) {
            Some(list) => {
                let mut rows = vec![self.nav_row("machine appearance", div().child("Appearance").into_any_element(), None, true, cx, move |this, _, _| this.push_gear(Gear::Appearance(server, None))).into_any_element()];
                for s in settings::grouping(list) {
                    let section = s.name.clone();
                    rows.push(self.nav_row(&format!("section {section}"), div().child(section.clone()).into_any_element(), None, true, cx, move |this, _, _| this.push_gear(Gear::Section(server, section.clone()))).into_any_element());
                }
                rows
            }
            None => vec![note(&if up { format!("Asking {name} for its settings…") } else { format!("Not connected to {name}") }).into_any_element()],
        };
        page = page.child(section(Some("This machine"), None, mine, None));
        if !spaces.is_empty() {
            let rows = spaces.into_iter().map(|(id, space)| self.nav_row(&format!("project {id}"), div().child(space).into_any_element(), None, true, cx, move |this, _, _| this.push_gear(Gear::Project(server, id.clone()))).into_any_element()).collect();
            page = page.child(section(Some("Projects"), None, rows, None));
        }
        let forget = self.nav_row("forget machine", div().text_color(rgb(racks::STOPPED)).child("Forget This Machine").into_any_element(), None, false, cx, move |this, _, _| this.ask_forget(server));
        page.child(section(None, None, vec![forget.into_any_element()], None))
    }

    /// One section of the machine's own settings, each row writing its `wheel.toml`.
    fn section_page(&mut self, server: usize, name: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let list = self.gear.lists.get(&(server, None)).cloned().unwrap_or_default();
        let rows = settings::grouping(&list).into_iter().filter(|s| s.name == name).flat_map(|s| s.settings).map(|s| self.setting_row(server, &s, Field::new(Layer::Global, &s.key, None), window, cx).into_any_element()).collect();
        form().child(section(None, None, rows, None))
    }

    /// One project's `wheel.toml`: Appearance, then every key a project may set, by section.
    fn project_page(&mut self, server: usize, space: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let up = self.remotes[server].up;
        let Some(list) = self.gear.lists.get(&(server, Some(space.to_owned()))).cloned() else {
            return form().child(section(None, None, vec![note(if up { "Asking the machine for its settings…" } else { "Not connected to the machine" }).into_any_element()], None));
        };
        let owned = space.to_owned();
        let appearance = self.nav_row("project appearance", div().child("Appearance").into_any_element(), None, true, cx, move |this, _, _| this.push_gear(Gear::Appearance(server, Some(owned.clone()))));
        let mut page = form().child(section(None, None, vec![appearance.into_any_element()], None));
        let shown: Vec<SettingInfo> = list.into_iter().filter(|s| !s.machine_only).collect();
        for s in settings::grouping(&shown) {
            let rows = s.settings.iter().map(|setting| self.setting_row(server, setting, Field::new(Layer::Project, &setting.key, Some(space)), window, cx).into_any_element()).collect();
            page = page.child(section(Some(&s.name), None, rows, None));
        }
        page
    }

    /// One key in one file: what that file sets, the layer below as the placeholder while it sets
    /// nothing, what wheeld refused or found wrong, and the key's help. Return saves; blank removes.
    fn setting_row(&mut self, server: usize, setting: &SettingInfo, field: Field, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let global = field.layer == Layer::Global;
        let stored = if global { setting.machine.clone() } else { setting.project.clone() };
        let inherited = if global { setting.default.clone() } else { setting.machine.clone().unwrap_or_else(|| setting.default.clone()) };
        let input = self.field_input(server, &field, stored.as_deref().unwrap_or_default(), &inherited, window, cx);
        let help = match (global, &stored) {
            (true, None) => format!("{} Not set: wheel's default.", setting.help),
            (true, Some(_)) => format!("{} Default: {}.", setting.help, setting.default),
            (false, None) => format!("{} Not set here: the global value.", setting.help),
            (false, Some(_)) => format!("{} Global: {inherited}.", setting.help),
        };
        let mut col = div().flex().flex_col().gap(px(4.)).px(px(SIDE)).py(px(10.))
            .child(div().flex().flex_row().items_center().gap(px(12.)).child(div().flex_none().child(settings::row_label(&setting.key))).child(div().flex_1().min_w_0().child(Input::new(&input).appearance(false).px_0())));
        if let Some(refusal) = self.gear.refusals.get(&(server, field.clone())) {
            col = col.child(caption(&format!("✕ {refusal}"), racks::STOPPED));
        }
        if let Some(problem) = &setting.problem {
            col = col.child(caption(&format!("⚠ {problem}"), racks::NEEDS_YOU));
        }
        col.child(caption(&help, racks::TEXT_SECONDARY)).child(div().font_family("Menlo").text_size(px(11.)).text_color(rgb(racks::TEXT_TERTIARY)).child(setting.key.clone()))
    }

    /// The input for `field`, made once; it shows `stored` again when another client changed it
    /// and the person is not typing in it.
    fn field_input(&mut self, server: usize, field: &Field, stored: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let id = format!("{server}|{:?}|{}|{}", field.layer, field.project.as_deref().unwrap_or_default(), field.key);
        if let Some((input, shown)) = self.gear.fields.get_mut(&id) {
            let input = input.clone();
            if shown != stored && !input.read(cx).focus_handle(cx).is_focused(window) {
                *shown = stored.to_owned();
                let stored = stored.to_owned();
                input.update(cx, |i, cx| i.set_value(stored, window, cx));
            }
            return input;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.to_owned()).default_value(stored.to_owned()));
        let owned = field.clone();
        cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let text = input.read(cx).value().to_string();
                this.set_setting(server, owned.clone(), &text);
                cx.notify();
            }
        })
        .detach();
        self.gear.fields.insert(id, (input.clone(), stored.to_owned()));
        input
    }

    /// Pickers over the `terminal.*`, `chat.*` and `code.*` keys, writing the machine's file or
    /// the project's.
    fn appearance_page(&mut self, server: usize, space: Option<&str>) -> gpui::Div {
        let list = self.gear.lists.get(&(server, space.map(str::to_owned))).cloned().unwrap_or_default();
        let layer = if space.is_some() { Layer::Project } else { Layer::Global };
        let find = |key: &str| list.iter().find(|s| s.key == key);
        // What the shown file holds for `key`: its own value, else the layer below's.
        let value = |key: &str| -> String {
            find(key).map(|s| match layer {
                Layer::Global => s.machine.clone().unwrap_or_else(|| s.default.clone()),
                Layer::Project => s.project.clone().or_else(|| s.machine.clone()).unwrap_or_else(|| s.default.clone()),
            }).unwrap_or_default()
        };
        let choices = |key: &str, fallback: &[&str]| -> Vec<String> {
            let listed = find(key).map(|s| s.choices.clone()).unwrap_or_default();
            if listed.is_empty() { fallback.iter().map(|s| s.to_string()).collect() } else { listed }
        };
        let sizes = |key: &str, low: i64, high: i64| -> Vec<String> {
            let (low, high) = find(key).map_or((low, high), |s| (s.min.map_or(low, |m| m as i64), s.max.map_or(high, |m| m as i64)));
            (low..=high).map(|n| n.to_string()).collect()
        };
        let menu_key = |key: &str| format!("gearset:{server}:{}|{}|{key}", if layer == Layer::Project { "project" } else { "global" }, space.unwrap_or_default());
        let picker = |this: &Self, key: &str, label: &str, options: Vec<String>, show: &dyn Fn(&str) -> String| -> AnyElement {
            let now = value(key);
            let entries: Vec<Entry> = options.iter().map(|o| Entry::action(o, &show(o), "").checked(*o == now)).collect();
            let menu = this.sheet_menu(&menu_key(key), label, entries, (160., ROW)).child(div().w_full().flex().flex_row().justify_end().gap(px(6.)).text_color(rgb(racks::TEXT_SECONDARY)).child(show(&now)).child(this.symbol("chevron.up.chevron.down", 12., racks::TEXT_TERTIARY)));
            div().flex().flex_row().items_center().h(px(ROW)).pl(px(SIDE)).pr(px(8.)).child(div().flex_1().child(label.to_owned())).child(menu).into_any_element()
        };
        let capitalized = |s: &str| settings::label(s);
        let points = |s: &str| format!("{s} pt");
        // Terminal fonts the phone offers; blank is the terminal's own.
        let font_now = value("terminal.font.family");
        let mut fonts: Vec<String> = ["", "Menlo", "Courier New", "Courier"].iter().map(|s| s.to_string()).collect();
        if !fonts.contains(&font_now) {
            fonts.push(font_now);
        }
        let themes = choices("terminal.theme", &["default", "solarized", "gruvbox", "github"]);
        let theme_now = value("terminal.theme");
        let swatches = div().flex().flex_row().gap(px(12.)).px(px(SIDE)).py(px(10.)).children(themes.iter().map(|name| {
            let look = wheel_gpui_core::terminal::Look::from_settings(&[SettingInfo { key: "terminal.theme".into(), value: name.clone(), ..list.iter().find(|s| s.key == "terminal.theme").cloned().unwrap_or_else(|| blank("terminal.theme")) }]);
            let palette = look.palette(true);
            let colour = |c: wheel_gpui_core::terminal::RgbColor| ((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32;
            let chosen = *name == theme_now;
            let key = menu_key("terminal.theme");
            let pick = name.clone();
            div().id(format!("theme {name}")).flex().flex_col().items_center().gap(px(4.)).cursor_pointer()
                .child(div().w(px(56.)).h(px(44.)).rounded(px(8.)).bg(rgb(colour(palette.background))).border(px(if chosen { 2. } else { 0.5 })).border_color(rgb(if chosen { racks::ACCENT } else { racks::LINE_SEPARATOR }))
                    .p(px(5.)).font_family("Menlo").text_size(px(9.)).text_color(rgb(colour(palette.foreground))).child("$ ls").child("src/"))
                .child(div().text_size(px(11.)).text_color(rgb(racks::TEXT_SECONDARY)).child(name.clone()))
                .on_mouse_down(MouseButton::Left, move |_, _, _| crate::native::picked_here(&key, &pick))
        }));
        let terminal = vec![
            swatches.into_any_element(),
            picker(self, "terminal.font.family", "Font", fonts, &|s: &str| if s.is_empty() { "SF Mono".into() } else { s.to_owned() }),
            picker(self, "terminal.font.size", "Size", sizes("terminal.font.size", 8, 36), &points),
            picker(self, "terminal.cursor.style", "Cursor", choices("terminal.cursor.style", &["block", "bar", "underline"]), &capitalized),
        ];
        let thinking = value("chat.thinking") != "hidden";
        let thinking_key = menu_key("chat.thinking");
        let chat = vec![
            picker(self, "chat.font.family", "Font", choices("chat.font.family", &["system", "serif", "rounded", "mono"]), &capitalized),
            picker(self, "chat.font.size", "Size", sizes("chat.font.size", 10, 22), &points),
            picker(self, "chat.density", "Density", choices("chat.density", &["compact", "comfortable", "spacious"]), &capitalized),
            div().id("show thinking").flex().flex_row().items_center().h(px(ROW)).px(px(SIDE)).child(div().flex_1().child("Show thinking")).child(crate::agent_settings::switch(thinking))
                .on_mouse_down(MouseButton::Left, move |_, _, _| crate::native::picked_here(&thinking_key, if thinking { "hidden" } else { "collapsed" }))
                .into_any_element(),
        ];
        let code_now = value("code.theme");
        let code = choices("code.theme", &["wheel-muted", "xcode", "github", "mono", "solarized"]).into_iter().map(|name| {
            let key = menu_key("code.theme");
            let chosen = name == code_now;
            div().id(format!("code {name}")).flex().flex_row().items_center().h(px(ROW)).px(px(SIDE)).child(div().flex_1().child(name.clone()))
                .when(chosen, |d| d.child(self.symbol("checkmark", 15., racks::ACCENT)))
                .on_mouse_down(MouseButton::Left, move |_, _, _| crate::native::picked_here(&key, &name))
                .into_any_element()
        }).collect();
        let file = find("terminal.theme");
        let footer = match layer {
            Layer::Global => format!("Saved to {} on the machine, so every Mac and iPhone paired with it match. A project's wheel.toml overrides it.", file.map_or("~/.wheel/wheel.toml".to_owned(), |s| settings::tilde(&s.machine_file))),
            Layer::Project => format!("Saved to {} on the machine. It overrides the machine's value here and on the Mac.", file.and_then(|s| s.project_file.clone()).map_or("the project's wheel.toml".to_owned(), |f| settings::tilde(&f))),
        };
        form().child(section(Some("Terminal theme"), None, terminal, None)).child(section(Some("Chat"), None, chat, None)).child(section(Some("Code theme"), None, code, Some(&footer)))
    }

    /// The machine's name, written to its `server.name` so every client paired with it shows it.
    fn rename_page(&mut self, server: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let remote = &self.remotes[server];
        let (current, up) = (remote.host_name.clone().unwrap_or_default(), remote.up);
        let field = Field::new(Layer::Global, "server.name", None);
        let input = self.field_input(server, &field, &current, "Hostname", window, cx);
        let draft = input.read(cx).value().to_string();
        let length = draft.chars().count();
        let save_on = up && length <= NAME_MOST && draft != current;
        let save = self.icon_button("rename save", "checkmark", "Save", save_on, cx, move |this, _, _| {
            this.set_setting(server, Field::new(Layer::Global, "server.name", None), &draft);
            this.gear_back();
        });
        let row = div().flex().flex_row().items_center().h(px(ROW)).pl(px(SIDE)).pr(px(4.)).child(div().flex_1().child(Input::new(&input).appearance(false).px_0())).child(save);
        let mut footer = format!("{length}/{NAME_MOST} · Leave it empty to use the machine's hostname.");
        if let Some(refusal) = self.gear.refusals.get(&(server, field)) {
            footer = format!("{footer}\n✕ {refusal}");
        }
        form().child(section(None, None, vec![row.into_any_element()], Some(&footer)))
    }

    /// A row that does `act` when tapped, with a chevron when it opens a page.
    fn nav_row(&self, id: &str, label: AnyElement, value: Option<String>, chevron: bool, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> gpui::Stateful<gpui::Div> {
        div().id(id.to_owned()).flex().flex_row().items_center().gap(px(8.)).min_h(px(ROW)).px(px(SIDE)).cursor_pointer()
            .child(div().flex_1().min_w_0().flex().child(label))
            .children(value.map(|v| div().text_color(rgb(racks::TEXT_SECONDARY)).child(v)))
            .when(chevron, |d| d.child(self.symbol("chevron.right", 13., racks::TEXT_TERTIARY)))
            .on_click(cx.listener(move |this, _, window, cx| {
                act(this, window, cx);
                cx.notify();
            }))
    }

    /// A round icon button with a tooltip; dimmed and inert while `on` is false.
    fn icon_button(&self, id: &str, symbol: &str, tip: &'static str, on: bool, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> gpui::Stateful<gpui::Div> {
        div().id(id.to_owned()).size(px(40.)).flex().items_center().justify_center().tooltip(wheel_plugin_view::tooltip::tip(tip))
            .child(self.symbol(symbol, 16., if on { racks::ACCENT } else { racks::TEXT_TERTIARY }))
            .when(on, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                act(this, window, cx);
                cx.notify();
            })))
    }

    /// Test hooks (`WHEEL_IOS_GEAR`): `machine:<n>` opens server n's page, then `section:<name>`,
    /// `project:<space>`, `appearance`, `rename`, `reorder` and `set:<key>=<value>` act on it;
    /// `forget:<n>` and `repair:<n>` act on server n.
    pub(crate) fn gear_hook(&mut self, hook: &str, cx: &mut Context<Self>) {
        for step in hook.split(',') {
            let server = match &self.sheet {
                Some(Sheet::Gear { stack }) => stack.iter().find_map(|g| if let Gear::Machine(s) = g { Some(*s) } else { None }),
                _ => None,
            };
            match step.split_once(':').unwrap_or((step, "")) {
                ("open", _) => self.open_gear(None, cx),
                ("machine", n) => self.open_gear(n.parse().ok(), cx),
                ("section", name) => server.into_iter().for_each(|s| self.push_gear(Gear::Section(s, name.to_owned()))),
                ("project", space) => server.into_iter().for_each(|s| self.push_gear(Gear::Project(s, space.to_owned()))),
                ("appearance", _) => server.into_iter().for_each(|s| self.push_gear(Gear::Appearance(s, None))),
                ("rename", _) => server.into_iter().for_each(|s| self.push_gear(Gear::Rename(s))),
                ("reorder", _) => self.gear.reordering = true,
                // The alert's Forget button, which a launch hook cannot tap.
                ("forget", n) => crate::native::picked_here(&format!("forget:{n}:-"), "forget"),
                // A tap on home's "No longer accepts this phone".
                ("repair", n) => {
                    self.repair = n.parse().ok();
                    cx.notify();
                }
                ("set", kv) => {
                    if let (Some(s), Some((key, value))) = (server, kv.split_once('=')) {
                        self.set_setting(s, Field::new(Layer::Global, key, None), value);
                    }
                }
                _ => log::info!("wheel-ios: gear hook {step} is not one"),
            }
        }
    }
}

/// A blank setting named `key`, to make a theme's look from.
fn blank(key: &str) -> SettingInfo {
    serde_json::from_value(serde_json::json!({"key": key, "value": "", "origin": "default", "default": "", "help": "", "machine_file": ""})).expect("a setting from its required fields")
}

/// The form a gear page is: sections down a scrolling column.
fn form() -> gpui::Div {
    div().flex().flex_col().px(px(SIDE)).pb(px(40.))
}

/// One section: an optional header (with a control at its end), its rows on a rounded card with
/// rules between them, and an optional footer.
fn section(header: Option<&str>, control: Option<AnyElement>, rows: Vec<AnyElement>, footer: Option<&str>) -> gpui::Div {
    let mut card = div().flex().flex_col().rounded(px(RADIUS)).bg(rgb(racks::SURFACE_CARD)).overflow_hidden();
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            card = card.child(div().h(px(0.5)).ml(px(SIDE)).bg(rgb(racks::LINE_SEPARATOR)));
        }
        card = card.child(row);
    }
    let head = (header.is_some() || control.is_some()).then(|| {
        div().flex().flex_row().items_center().px(px(SIDE)).pb(px(6.)).min_h(px(28.)).text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY))
            .child(div().flex_1().child(header.unwrap_or_default().to_uppercase()))
            .children(control)
    });
    div().flex().flex_col().pt(px(GAP)).children(head).child(card)
        .children(footer.map(|f| div().px(px(SIDE)).pt(px(6.)).text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(f.to_owned())))
}

/// A row naming a value it does not change.
fn value_row(label: &str, value: &str) -> gpui::Div {
    div().flex().flex_row().items_center().h(px(ROW)).px(px(SIDE)).child(label_value(label, value))
}

fn label_value(label: &str, value: &str) -> AnyElement {
    div().flex().flex_row().flex_1().gap(px(8.)).child(div().flex_1().child(label.to_owned())).child(div().text_color(rgb(racks::TEXT_SECONDARY)).truncate().child(value.to_owned())).into_any_element()
}

/// A line of text in a section where its rows will be.
fn note(text: &str) -> gpui::Div {
    div().flex().items_center().min_h(px(ROW)).px(px(SIDE)).text_color(rgb(racks::TEXT_SECONDARY)).child(text.to_owned())
}

fn caption(text: &str, colour: u32) -> gpui::Div {
    div().text_size(px(12.)).text_color(rgb(colour)).child(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_setting_parses() {
        assert_eq!(blank("terminal.theme").key, "terminal.theme");
    }
}
