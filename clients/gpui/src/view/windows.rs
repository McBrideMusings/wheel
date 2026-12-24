//! This window as `wheel window` and the window menus see it (AppModel+Windows.swift,
//! TitleRow.swift's WindowTitle, SessionMenu.swift): the record it writes to the app's list of
//! windows, its name and the title field that edits it, closing it, Rename Session…, and placing
//! a space in this window for `wheel window space-move`.
use gpui::rems;
use super::*;
use super::settings::{DIM, LINE, TEXT};
use crate::windows::{self, Record};
use gpui::WindowBounds;
use serde_json::{Value, json};
use wheel_proto::WindowCommand;

/// How long a space moved into this window's session waits to be shown, in ms (`pendingActive`).
const PLACE_WAIT_MS: u64 = 10_000;

/// What a name field edits.
#[derive(Clone, Debug, PartialEq)]
pub enum NameTarget {
    /// This window's name, in the title row.
    Window,
    /// A session's name, in the Rename Session card.
    Session(String),
    /// The Add Remote Host panel: the attempt whose result it waits for while it connects, why
    /// the last try failed, and the https:// address whose pairing code the field now takes.
    Server { attempt: Option<u64>, error: Option<String>, code_for: Option<String> },
}
#[derive(Clone, Debug, PartialEq)]
pub struct NameEdit {
    pub target: NameTarget,
    pub draft: String,
}

/// A number no other Add Remote Host attempt in this app has, so a window's panel knows its own.
fn next_attempt() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Client {
    // MARK: The record

    /// What this window says about itself to the app's list of windows.
    pub fn record(&self) -> Record {
        Record { id: self.window_id.clone(), server: self.endpoint.server().to_owned(), name: self.win.window_name.clone(), session: self.session_id.clone(), active: self.space_id.clone(), sidebar: self.win.sidebar_open, sidebar_width: self.win.sidebar_width, collapsed: self.win.sidebar_collapsed.iter().cloned().collect(), pinned: self.win.pinned, mode: self.win.mode.clone(), zoomed: self.saved_zoom() }
    }
    /// Measure which display this window is on and where, and write it to the app's list, which
    /// saves it (saved.rs); a window off every display keeps its last place.
    pub fn measure_place(&self, window: &Window, cx: &App) {
        if self.parked || self.solo.is_some() {
            return;
        }
        let Some(display) = window.display(cx).and_then(|d| d.uuid().ok()) else { return };
        let (bounds, fullscreen) = match window.window_bounds() {
            WindowBounds::Fullscreen(b) => (b, true),
            WindowBounds::Windowed(b) | WindowBounds::Maximized(b) => (b, false),
        };
        let frame = [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height].map(f32::from);
        if frame[2] > 0. && frame[3] > 0. {
            windows::with(|r| r.set_place(&self.window_id, crate::saved::Place { display: display.to_string(), frame, fullscreen }));
        }
    }
    /// The zoom this window saves: the shown space's, or the restored one still waiting for its layout.
    pub(super) fn saved_zoom(&self) -> Option<String> {
        self.zoomed_here().map(str::to_owned).or_else(|| self.pending_zoom.clone())
    }
    /// Show what a restored window showed: its body's mode, and its zoomed pane once a layout lists it.
    /// A mode this client does not offer is left on the next frame (`sync_mode`).
    pub fn restore_view(&mut self, mode: Option<String>, zoomed: Option<String>) {
        if let Some(mode) = mode {
            self.win.mode = mode;
        }
        self.pending_zoom = zoomed;
        self.publish();
    }
    /// Write this window's record to the app's list.
    pub fn publish(&self) {
        if self.parked || self.solo.is_some() {
            return;
        }
        match self.little_record() {
            Some(little) => windows::with(|r| r.put_little(little)),
            None => windows::with(|r| r.put(self.record())),
        }
    }
    /// What opening a window like this one needs: the pane host, the endpoint and the test mode.
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }
    pub fn opener(&self) -> (Endpoint, bool) {
        (self.endpoint.clone(), self.hidden)
    }
    /// The wheeld this window shows, as the app keys its connection (`Endpoint::server`).
    pub fn server(&self) -> &str {
        self.endpoint.server()
    }
    pub fn layout_lists(&self) -> (Vec<Session>, Vec<Space>) {
        (self.sessions.clone(), self.spaces.clone())
    }
    /// The window's title: its name, else the space shown, else "Wheel".
    pub fn window_title(&self) -> String {
        windows::title(&self.record(), &self.spaces)
    }

    // MARK: Naming

    /// Name the window; an empty name clears it, so the title shows the space again.
    pub fn set_window_name(&mut self, name: Option<String>) {
        let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        if self.win.window_name != name {
            self.log_local(format!("window {} named {}", self.short_id(), name.as_deref().unwrap_or("(none)")));
            self.win.window_name = name;
        }
        self.publish();
    }
    fn short_id(&self) -> &str {
        &self.window_id[..self.window_id.len().min(12)]
    }
    /// Rename Window…: the title row's session pill shows a field holding the name, or a card does while the sidebar shows.
    pub fn begin_window_rename(&mut self) {
        self.close_title_menu();
        self.rename = None;
        self.name_edit = Some(NameEdit { target: NameTarget::Window, draft: self.win.window_name.clone().unwrap_or_default() });
        self.sync_overlay();
    }
    /// Rename Session…: a card with the session's name in a field.
    pub fn begin_session_rename(&mut self, session: &str) {
        let Some(name) = self.sessions.iter().find(|s| s.id == session).map(|s| s.name.clone()) else { return };
        self.close_title_menu();
        self.rename = None;
        self.name_edit = Some(NameEdit { target: NameTarget::Session(session.to_owned()), draft: name });
        self.sync_overlay();
    }
    pub fn cancel_name_edit(&mut self) {
        if self.name_edit.take().is_some() {
            self.sync_overlay();
        }
    }
    /// Return in a name field: the window takes the name (none when empty); a session's name is
    /// sent to wheeld, and an empty one is not.
    pub fn commit_name_edit(&mut self) {
        let Some(edit) = self.name_edit.take() else { return };
        match edit.target {
            NameTarget::Window => self.set_window_name(Some(edit.draft)),
            NameTarget::Session(ref session) => {
                let name = edit.draft.trim().to_owned();
                if name.is_empty() {
                    self.name_edit = Some(edit);
                    return;
                }
                let session = session.clone();
                if self.sessions.iter().any(|s| s.id == session && s.name != name) {
                    self.log_local(format!("rename session {session} to {name}"));
                    self.send_layout(|req| ClientMsg::SessionRename { req: Some(req), session, name });
                }
            }
            NameTarget::Server { attempt: Some(_), .. } => {
                self.name_edit = Some(edit);
                return;
            }
            NameTarget::Server { code_for: None, .. } => {
                match crate::servers::typed(&crate::servers::load(&crate::servers::default_file()), &edit.draft) {
                    Err(error) => self.name_edit = Some(NameEdit { target: NameTarget::Server { attempt: None, error: Some(error), code_for: None }, draft: edit.draft }),
                    Ok(crate::servers::Typed::Https(url)) => {
                        self.name_edit = Some(NameEdit { target: NameTarget::Server { attempt: None, error: None, code_for: Some(url) }, draft: String::new() });
                    }
                    Ok(crate::servers::Typed::Ssh(url) | crate::servers::Typed::Tailnet(url)) => {
                        self.log(format!("add host: {url}"));
                        let attempt = next_attempt();
                        self.name_edit = Some(NameEdit { target: NameTarget::Server { attempt: Some(attempt), error: None, code_for: None }, draft: edit.draft });
                        crate::directory::ask(crate::directory::Ask::Add { window: self.window_id.clone(), attempt, url });
                    }
                }
                return;
            }
            NameTarget::Server { code_for: Some(url), .. } => {
                let code = edit.draft.trim().to_owned();
                if code.is_empty() {
                    self.name_edit = Some(NameEdit { target: NameTarget::Server { attempt: None, error: Some("Paste the pairing code first".into()), code_for: Some(url) }, draft: edit.draft });
                    return;
                }
                self.log(format!("add host: pairing with {url}"));
                let attempt = next_attempt();
                self.name_edit = Some(NameEdit { target: NameTarget::Server { attempt: Some(attempt), error: None, code_for: Some(url.clone()) }, draft: edit.draft });
                crate::directory::ask(crate::directory::Ask::Pair { window: self.window_id.clone(), attempt, code, address: Some(url) });
                return;
            }
        }
        self.sync_overlay();
    }
    /// Return commits, Escape cancels, the field's input takes the edits; false when no field is up.
    pub fn name_key(&mut self, key: &str, command: bool) -> bool {
        if self.name_edit.is_none() {
            return false;
        }
        match key {
            "escape" => self.cancel_name_edit(),
            "enter" => self.commit_name_edit(),
            _ => return !command,
        }
        true
    }
    pub fn renaming_window(&self) -> bool {
        self.name_edit.as_ref().is_some_and(|e| e.target == NameTarget::Window)
    }

    // MARK: Closing

    /// Close Window, the red light and `wheel window close` close the window at once, and each
    /// logs it here first: a session no other window shows keeps running in the background, and a
    /// little window's space goes back to its tab.
    pub fn log_close(&mut self) {
        let what = if self.is_little() { "little window" } else { "window" };
        self.log(format!("{what} {} closed", self.short_id()));
    }
    /// Close Window and the palette's action: the window goes on its next frame.
    pub fn request_close_window(&mut self) {
        self.log_close();
        self.close_window_requested = true;
    }

    // MARK: Placing a space

    /// Move `space` into the session this window shows and show it here once wheeld's layout
    /// holds it there (AppModel.place(_:in:)): at the end of its spaces, even when it is one of
    /// them already. False when the window shows no session or the space is not listed.
    pub fn place(&mut self, space: &str) -> bool {
        let Some(session) = self.session_id.clone() else { return false };
        if !self.spaces.iter().any(|s| s.id == space) {
            return false;
        }
        self.pending_show = Some((space.to_owned(), settings::now_ms()));
        let space = space.to_owned();
        self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space, session, index: None });
        true
    }
    /// Show `space` once this window's session holds it, now when it does already.
    pub fn show_pane_when_listed(&mut self, space: String, pane: String) {
        self.pending_pane = Some(pane);
        self.show_when_listed(space);
    }
    pub fn show_when_listed(&mut self, space: String) {
        self.pending_show = Some((space, settings::now_ms()));
        // While the link is down the layout held is the last server's, whose ids may match: the
        // next layout resolves it.
        if self.link == Link::Up {
            self.show_placed();
            self.sync_view();
        }
    }
    /// A layout arrived: a space waiting to show does so once this window's session holds it.
    pub(super) fn show_placed(&mut self) {
        let Some((space, at)) = self.pending_show.clone() else { return };
        if settings::now_ms().saturating_sub(at) > PLACE_WAIT_MS {
            self.pending_show = None;
        } else if self.session_spaces().iter().any(|s| s.id == space) {
            self.pending_show = None;
            self.space_id = Some(space);
            if let Some(pane) = self.pending_pane.take() {
                self.reveal_pane(&pane);
            }
        }
    }

    // MARK: Answering wheeld

    /// Send what a window command came to back to wheeld, and log it.
    pub fn window_answer(&mut self, id: u64, command: &WindowCommand, result: Result<Value, String>) {
        let message = match result {
            Ok(data) => {
                self.log(format!("window command {command:?} answered: {data}"));
                ClientMsg::WindowAnswer { id, data: Some(data), error: None }
            }
            Err(error) => {
                self.log(format!("window command {command:?} refused: {error}"));
                ClientMsg::WindowAnswer { id, data: None, error: Some(error) }
            }
        };
        self.send(&message);
    }

    // MARK: Drawing

    /// The title text while the sidebar is open: the name in bold with the space after it, or
    /// the space alone; the name field while Rename Window is up.
    pub(super) fn window_title_element(&self, label: &str) -> gpui::Div {
        if let Some(edit) = self.name_edit.as_ref().filter(|e| e.target == NameTarget::Window) {
            let shown = self.field_element(&super::fields::FieldId::WindowName, &edit.draft);
            return div().w(px(220.)).h(px(22.)).px(px(6.)).rounded_sm().bg(rgb(crate::racks::BG_PANE)).border_1().border_color(rgb(crate::racks::ACCENT)).overflow_hidden().whitespace_nowrap().text_sm().flex().items_center().child(shown);
        }
        match &self.win.window_name {
            Some(name) => div().flex().items_center().gap(px(6.)).overflow_hidden().whitespace_nowrap()
                .child(div().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(name.clone()))
                .children(self.space().map(|s| div().text_color(rgb(DIM)).child(s.name.clone()))),
            None => div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(label.to_owned()),
        }
    }
    /// The dimmed backdrop a card sits on; it takes every press under it.
    fn scrim(width: f32, height: f32, card: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        div().absolute().left_0().top_0().w(px(width)).h(px(height)).bg(rgba(crate::racks::SCRIM_RGBA)).flex().justify_center().items_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(card)
    }
    /// The Rename Session card: the field, Cancel and Rename (SessionMenu.askName). Rename Window
    /// takes it too while the sidebar shows, since the title row then has no session pill to hold the field.
    pub(super) fn session_name_overlay(&self, width: f32, height: f32, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let edit = self.name_edit.as_ref().filter(|e| matches!(e.target, NameTarget::Session(_)) || (e.target == NameTarget::Window && self.sidebar_shown()))?;
        let heading = if edit.target == NameTarget::Window { "Rename window" } else { "Rename session" };
        let button = |label: &'static str, yes: bool, cx: &mut Context<Self>| {
            div().px_3().py_1().rounded_sm().cursor_pointer().bg(rgb(if yes { crate::racks::SURFACE_SELECTED } else { crate::racks::SURFACE_CONTROL })).child(label)
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    if yes { this.commit_name_edit() } else { this.cancel_name_edit() }
                    cx.stop_propagation();
                    cx.notify();
                }))
        };
        let card = div().w(px(320f32.min(width - 32.))).flex().flex_col().gap_2().p_4().rounded_md().bg(rgb(crate::racks::SURFACE_SHEET)).border_1().border_color(rgb(LINE)).text_color(rgb(TEXT))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(heading))
            .child(div().h(px(24.)).px(px(6.)).rounded_sm().bg(rgb(crate::racks::BG_PANE)).border_1().border_color(rgb(crate::racks::ACCENT)).overflow_hidden().whitespace_nowrap().flex().items_center().child(self.field_element(&super::fields::FieldId::WindowName, &edit.draft)))
            .child(div().flex().justify_end().gap_2().mt_2().child(button("Cancel", false, cx)).child(button("Rename", true, cx)));
        Some(Self::scrim(width, height, card, cx))
    }

    // MARK: State for checks

    /// `/state` `window_info`: this window's record, its title and the name field.
    pub fn window_json(&self) -> Value {
        json!({
            "id": self.window_id,
            "name": self.win.window_name,
            "title": self.window_title(),
            "name_edit": self.name_edit.as_ref().map(|e| json!({"target": match &e.target { NameTarget::Window => "window".to_owned(), NameTarget::Session(s) => format!("session:{s}"), NameTarget::Server { .. } => "server".to_owned() }, "error": match &e.target { NameTarget::Server { error, .. } => error.clone(), _ => None }, "code_for": match &e.target { NameTarget::Server { code_for, .. } => code_for.clone(), _ => None }, "busy": matches!(e.target, NameTarget::Server { attempt: Some(_), .. }), "draft": e.draft})),
            "windows": windows::with(|r| windows::ls(r, self.endpoint.server(), &self.sessions, &self.spaces)),
            "little": self.little_json(),
        })
    }
}

// MARK: Servers

impl Client {
    /// The tasks feeding this client its connection's events and, once, its terms' streams' events.
    pub fn set_pump(&mut self, task: gpui::Task<()>, streams: Option<gpui::Task<()>>) {
        self.pump = Some(task);
        if streams.is_some() {
            self.term_pump = streams;
        }
    }
    /// A switch to `server` waits for that wheeld's first state, this client shown meanwhile.
    pub fn await_switch(&mut self, server: &str) {
        self.switching_to = Some(server.to_owned());
    }
    /// A switch still waiting for its wheeld is dropped: the person chose something else.
    pub fn cancel_switch(&mut self) {
        if let Some(server) = self.switching_to.take() {
            self.log(format!("window {}: switch to {server} dropped before it answered", self.short_id()));
        }
    }
    pub fn awaits(&self, server: &str) -> bool {
        self.switching_to.as_deref() == Some(server)
    }
    /// Its wheeld has answered, or said it cannot.
    pub fn heard(&self) -> bool {
        self.link != Link::Connecting
    }
    pub fn is_parked(&self) -> bool {
        self.parked
    }
    /// A client made to be held until its window shows it.
    pub fn start_parked(&mut self) {
        self.parked = true;
        self.native.park();
    }
    /// Show `session` once this client's wheeld lists it.
    pub fn prefer_session(&mut self, session: &str) {
        self.cancel_switch();
        if self.sessions.is_empty() {
            self.session_id = Some(session.to_owned());
        } else {
            self.select_session(session);
        }
    }
    /// The window is about to show another wheeld's client: everything loaded stays as it is, its
    /// native views hide, wheeld hears the window shows nothing, and the window's state is handed on.
    pub fn park(&mut self, cx: &mut Context<Self>) -> WindowState {
        self.close_voice();
        // A fed pane nobody can see has no button to stop it.
        self.end_feeds("the window shows another server");
        // A recording nothing would show stops, as when the window closes.
        self.drop_dictation();
        // Nothing floats over the grid when the window comes back to it. A point outside the
        // window closes every menu and name field.
        self.press_away(-1., -1.);
        self.close_command_palette();
        self.close_settings();
        self.close_shortcuts();
        self.close_conversations();
        self.close_pane_info();
        self.close_processes();
        self.close_pairing_window();
        self.name_edit = None;
        self.usage_open = false;
        self.confirmation = None;
        self.menu = None;
        self.cancel_space_drag(false);
        self.cancel_pane_drag();
        self.refresh_for_space_hover(cx);
        self.drag = None;
        self.end_sidebar_edge();
        self.end_files_divider();
        self.key_down = None;
        self.hover = None;
        self.preview = None;
        self.switching_to = None;
        self.sidebar_more = false;
        self.parked = true;
        self.native.park();
        self.sound_parked(cx);
        // What the host just hid, so the next draw places what it shows again.
        for placement in self.placed.values_mut() {
            placement.1 = true;
        }
        for placement in self.embed_slots.values_mut().filter_map(|(_, p)| p.as_mut()) {
            placement.1 = true;
        }
        for placement in self.card_views.values_mut() {
            placement.1 = true;
        }
        self.files.hid();
        self.routed.clear();
        self.footer_overlay = false;
        let _ = self.out.send(crate::daemon::frame(&ClientMsg::View { req: None, window: self.window_id.clone(), session: None, space: None, pane: None }));
        self.reported = None;
        self.log(format!("window {}: server {} kept, not shown", self.short_id(), self.endpoint.server()));
        cx.notify();
        std::mem::take(&mut self.win)
    }
    /// The window shows this client again, as it was left.
    pub fn unpark(&mut self, state: WindowState, window: &mut Window, cx: &mut Context<Self>) {
        self.win = state;
        self.parked = false;
        self.native.unpark();
        self.sync_overlay();
        self.rebuild_keymap();
        self.sync_view();
        self.publish();
        self.handle.focus(window, cx);
        self.invalidate_bodies(cx);
        // A menu item waits only for the host it was chosen on, and a host that could not be
        // reached takes it with it, though it said so while this client was not shown.
        let down = matches!(self.link, Link::Down(_));
        self.win.after_switch.take_if(|(host, ..)| down || host.as_str() != self.endpoint.server());
        self.run_after_switch();
        self.log(format!("window {}: shows server {}", self.short_id(), self.endpoint.server()));
        cx.notify();
    }
    /// Add Remote Host…: a panel with a field for the host's address.
    pub fn begin_add_server(&mut self) {
        self.close_title_menu();
        self.rename = None;
        self.name_edit = Some(NameEdit { target: NameTarget::Server { attempt: None, error: None, code_for: None }, draft: String::new() });
        self.sync_overlay();
    }
    /// The host Add Remote Host… asked for was added, and the panel closes, or it says why not.
    pub fn paired(&mut self, attempt: u64, result: Result<String, String>) {
        // A result for an attempt the panel no longer waits for (cancelled, or another since)
        // leaves the panel alone; a host it added is listed all the same.
        let waiting = match &mut self.name_edit {
            Some(NameEdit { target: NameTarget::Server { attempt: waiting, error, .. }, .. }) if *waiting == Some(attempt) => Some((waiting, error)),
            _ => None,
        };
        let Some((waiting, shown)) = waiting else {
            self.log(format!("add host: attempt {attempt} ended after the panel moved on: {}", result.as_deref().unwrap_or_else(|e| e)));
            return;
        };
        match result {
            Ok(name) => {
                self.name_edit = None;
                self.log_local(format!("add host: added {name}"));
                self.sync_overlay();
            }
            Err(error) => {
                (*waiting, *shown) = (None, Some(error.clone()));
                self.log(format!("add host: failed: {error}"));
            }
        }
    }
    /// Something the directory did for this window failed: say so in a notice.
    /// One toast per server, so a second machine's error leaves the first to be read.
    pub fn directory_error(&mut self, server: &str, text: String) {
        self.log(text.clone());
        self.post(crate::toasts::Toast::posted(format!("directory:{server}"), crate::toasts::Level::Error, text, None));
    }
    /// The Add Remote Host panel: a search-style field over one centred line that says what to
    /// type, then Connecting…, Pairing… or the error in its place. Return adds; a click outside
    /// cancels.
    pub(super) fn add_server_overlay(&self, width: f32, height: f32, cx: &mut Context<Self>) -> Option<gpui::Div> {
        use crate::racks;
        let edit = self.name_edit.as_ref()?;
        let NameTarget::Server { attempt, error, code_for } = &edit.target else { return None };
        let busy = attempt.is_some();
        let host = code_for.as_deref().and_then(wheel_proto::hosts::host_of);
        let (line, colour) = match (busy, error, host) {
            (true, _, None) => ("Connecting…".to_owned(), racks::TEXT_SECONDARY),
            (true, _, Some(_)) => ("Pairing…".to_owned(), racks::TEXT_SECONDARY),
            (false, Some(e), _) => (e.clone(), racks::STOPPED),
            (false, None, Some(host)) => (format!("Paste the pairing code from {host}"), racks::TEXT_SECONDARY),
            (false, None, None) => ("Type an ssh:// login or https:// address".to_owned(), racks::TEXT_SECONDARY),
        };
        let field = div().h(px(28.)).rounded(px(8.)).bg(rgb(racks::SURFACE_RAISED)).px(px(8.)).flex().items_center().gap(px(6.)).text_size(rems(13. / 16.)).text_color(rgb(racks::TEXT_PRIMARY))
            .children(self.symbol("magnifyingglass", 12., racks::TEXT_SECONDARY))
            .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(self.field_element(&super::fields::FieldId::WindowName, &edit.draft)));
        // A fixed-height line: Pairing… or an error replaces the hint without resizing the panel.
        let hint = div().h(px(44.)).px(px(8.)).flex().items_center().justify_center().text_size(rems(13. / 16.)).text_color(rgb(colour))
            .child(div().min_w(px(0.)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(line));
        let panel = div().absolute().top(px(HEADER + 34.)).left(px(((width - 328.) / 2.).max(16.))).w(px(328f32.min(width - 32.))).p(px(4.))
            .rounded(px(racks::desktop::MENU_RADIUS)).bg(rgba(racks::MENU_BG_RGBA)).border_1().border_color(rgb(racks::MENU_BORDER)).shadow_lg()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(field)
            .child(hint);
        Some(div().absolute().left_0().top_0().w(px(width)).h(px(height))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                if !busy {
                    this.cancel_name_edit();
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(panel))
    }
}
