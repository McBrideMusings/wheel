//! The standalone macOS Settings window and its daemon-backed preference pages.
use super::*;
use gpui::Focusable as _;
use crate::settings::{self as model, BuiltinAction, Field, Layer, Model, Tab, Topic};
use wheel_proto::{PresetAction, PresetArea, OnEdited, SettingKind};

/// The requests the window has out, so their answers are told apart.
#[derive(Debug, Default)]
pub struct SettingsReqs {
    pub list: Option<u64>,
    pub changes: HashMap<u64, Field>,
    pub homes: HashMap<u64, (Field, String)>,
    pub status: Option<u64>,
    pub presets: Option<u64>,
    /// The save whose reply clears the typed name.
    pub preset_save: Option<u64>,
    /// The 5 s re-ask of `status` while the window is open, whose reply carries only log shipping news.
    pub status_poll: Option<u64>,
    pub files: HashMap<u64, Layer>,
    pub guidance: Option<u64>,
    /// `guidance_path` requests, each with whether the file is launched when the path arrives.
    pub guidance_open: HashMap<u64, bool>,
    /// Built-in requests, each with the built-in it is about ("" for a listing).
    pub builtins: HashMap<u64, String>,
    pub pairing: Option<u64>,
    /// The `remote_info` request whose answer runs the menu bar's pairing ask.
    pub pairing_remote: Option<u64>,
    pub tailnet: Option<u64>,
}

/// What the keyboard types into while the window is open.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsEdit {
    Field(Field),
    Search(Topic),
    /// The name a preset of this topic's settings is saved under.
    PresetName(Topic),
    /// The sidebar's "Search Settings", which is always drawn.
    Filter,
    /// The list filter of a new pane shortcut's slot.
    Shortcut(usize),
    /// The Connections page's address or pairing code field.
    HostAddress,
}

pub(super) const PANEL: u32 = crate::racks::SURFACE_SHEET;
pub(super) const BOX: u32 = crate::racks::SURFACE_CARD;
pub(super) const LINE: u32 = crate::racks::LINE_HAIRLINE;
pub(super) const TEXT: u32 = crate::racks::TEXT_PRIMARY;
pub(super) const DIM: u32 = crate::racks::TEXT_SECONDARY;
pub(super) const SELECTED: u32 = crate::racks::SURFACE_SELECTED;
const ORANGE: u32 = crate::racks::NEEDS_YOU;
const RED: u32 = crate::racks::STOPPED;
const GREEN: u32 = crate::racks::DONE;

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Where the settings page is drawn.
#[derive(Clone, Copy)]
enum SettingsPlace<'a> {
    /// The settings window, which holds its own focus and keys.
    Window(&'a FocusHandle),
    Pane { width: f32 },
}

/// Narrower than this, a settings pane's sections are icons alone.
const NARROW_PANE: f32 = 640.;

/// The preference window borrows its workspace's model without keeping that workspace alive.
struct SettingsWindow {
    client: gpui::WeakEntity<Client>,
    focus: FocusHandle,
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus.clone();
        self.client.update(cx, |client, cx| {
            client.settings_page(window, SettingsPlace::Window(&focus), cx)
        }).unwrap_or_else(|_| div())
    }
}

impl Client {
    // Opening and closing

    /// Open from the active workspace so Project and Devices have the right context.
    pub fn open_settings(&mut self) {
        self.settings_present = true;
        if self.settings_open {
            return;
        }
        self.settings_open = true;
        if self.settings.tab == Tab::Speech {
            crate::speech::send(crate::speech::Cmd::VoicesList);
        }
        if self.settings.tab == Tab::Connections {
            self.look_for_hosts();
            self.settings_edit = Some(SettingsEdit::HostAddress);
        }
        self.settings.project = self.space_id.clone().or_else(|| self.spaces.first().map(|s| s.id.clone()));
        self.ask_settings();
        self.ask_settings_status();
        self.ask_remote();
        self.check_command_line();
    }

    pub fn close_settings(&mut self) {
        self.settings_open = false;
        self.settings_present = false;
        self.settings_edit = None;
        self.settings_query.clear();
        self.fields.retain(|id, _| !id.is_settings());
        self.settings.builtins.edited = None;
        self.settings_confirmation = None;
    }

    pub fn settings_handle(&self) -> Option<gpui::AnyWindowHandle> {
        self.settings_window.map(Into::into)
    }

    pub(super) fn sync_settings_window(&mut self, cx: &mut Context<Self>) {
        let present = std::mem::take(&mut self.settings_present);
        if self.settings_open {
            self.poll_settings(cx);
        }
        if let Some(handle) = self.settings_window {
            if !self.settings_open {
                self.settings_window = None;
                cx.defer(move |cx| { let _ = handle.update(cx, |_, window, _| window.remove_window()); });
            } else if present && !self.hidden {
                cx.defer(move |cx| { let _ = handle.update(cx, |_, window, _| window.activate_window()); });
            }
        } else if self.settings_open && present {
            let client = cx.weak_entity();
            let hidden = self.hidden;
            cx.defer(move |cx| {
                let Some(owner) = client.upgrade().filter(|owner| owner.read(cx).settings_open) else { return };
                let title = owner.read(cx).settings_title().0;
                let options = gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::centered(gpui::size(px(900.), px(690.)), cx)),
                    window_min_size: Some(gpui::size(px(760.), px(480.))),
                    titlebar: Some(gpui::TitlebarOptions { title: Some(title.into()), ..Default::default() }),
                    focus: !hidden,
                    show: !hidden,
                    ..Default::default()
                };
                let result = cx.open_window(options, |window, cx| {
                    let content = cx.new(|cx| {
                        cx.observe(&owner, |_, _, cx| cx.notify()).detach();
                        cx.observe_release_in(&owner, window, |_, _, window, _| window.remove_window()).detach();
                        SettingsWindow { client: client.clone(), focus: cx.focus_handle() }
                    });
                    let owner = client.clone();
                    let id = window.window_handle();
                    window.on_window_should_close(cx, move |_, cx| {
                        let _ = owner.update(cx, |client, cx| {
                            if client.settings_handle() == Some(id) {
                                client.settings_window = None;
                                client.close_settings();
                                cx.notify();
                            }
                        });
                        true
                    });
                    cx.new(|cx| Root::new(content, window, cx))
                });
                owner.update(cx, |owner, cx| {
                    match result {
                        Ok(handle) => owner.settings_window = Some(handle),
                        Err(error) => {
                            eprintln!("could not open Settings: {error}");
                            owner.close_settings();
                        }
                    }
                    cx.notify();
                });
            });
        }
    }

    pub(super) fn scroll_settings_to_top(&mut self) {
        self.settings_scroll.set_offset(gpui::Point::default());
        self.settings_pane_scroll.set_offset(gpui::Point::default());
    }

    pub fn settings_tab(&mut self, tab: Tab) {
        if self.settings.tab != tab || !self.settings_query.is_empty() {
            self.scroll_settings_to_top();
        }
        self.settings.tab = tab;
        self.settings_query.clear();
        self.settings_edit = None;
        match tab {
            Tab::Artifacts => self.ask_builtins(),
            Tab::Guidance => self.ask_guidance(),
            Tab::Devices => {
                self.ask_remote();
            }
            Tab::General => self.ask_settings_status(),
            Tab::Speech => crate::speech::send(crate::speech::Cmd::VoicesList),
            Tab::Connections => {
                self.look_for_hosts();
                self.settings_edit = Some(SettingsEdit::HostAddress);
            }
            _ => {}
        }
    }

    /// The Project tab's list: edit this space's `wheel.toml`.
    pub fn select_settings_project(&mut self, id: &str) {
        if self.settings.project.as_deref() == Some(id) {
            return;
        }
        self.settings.project = Some(id.to_owned());
        self.settings_edit = None;
        self.ask_settings();
    }

    // Requests

    pub(super) fn settings_req(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    /// Ask for every setting as it resolves for the chosen project; with no project it is the
    /// machine-wide view.
    pub fn ask_settings(&mut self) {
        if self.link != Link::Up {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.list = Some(req);
        let project = self.settings.project.clone();
        self.settings.asking(project.as_deref());
        self.send(&ClientMsg::SettingsLs { req: Some(req), space: project });
    }

    /// List the presets again, when wheeld has any.
    fn ask_presets(&mut self) {
        self.preset_action(PresetAction::Ls, None, String::new());
    }

    /// One preset request; its reply is the list as it then stands.
    pub fn preset_action(&mut self, action: PresetAction, area: Option<PresetArea>, name: String) {
        if self.link != Link::Up || !self.server_has("preset") {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.presets = Some(req);
        if action != PresetAction::Ls {
            self.preset_refusal = None;
        }
        self.send(&ClientMsg::Preset { req: Some(req), action, area, name });
    }

    /// Save the typed name's preset of `topic`'s settings; a blank name saves nothing.
    fn save_preset(&mut self, topic: Topic) {
        let name = self.preset_name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.preset_action(PresetAction::Save, preset_area(topic), name);
        // The name stays typed until wheeld takes it.
        self.settings_reqs.preset_save = self.settings_reqs.presets;
        self.settings_edit = None;
    }

    /// The saved looks of a topic, above its rows: press a name to use it, the bin to remove it,
    /// and save the values in force under a new name.
    fn presets_box(&mut self, topic: Topic, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let area = preset_area(topic)?;
        if !self.server_has("preset") {
            return Some(boxed(div().px_3().py_2().text_color(rgb(DIM)).child("Restart the server to use presets.")));
        }
        let mut rows = div().flex().flex_col();
        let listed: Vec<wheel_proto::PresetInfo> = self.presets.iter().filter(|p| p.area == area).cloned().collect();
        for (index, preset) in listed.into_iter().enumerate() {
            let (used, removed) = (preset.name.clone(), preset.name.clone());
            let mark = preset.current.then(|| self.symbol("checkmark", 12., TEXT)).flatten();
            rows = rows.child(div().flex().items_center().gap_2().px_3().py_1()
                .child(div().w(px(16.)).flex_none().children(mark))
                .child(div().id(("preset-use", index)).flex_1().min_w(px(0.)).cursor_pointer().tooltip(crate::tooltip::tip("Use this preset")).child(preset.name)
                    .on_mouse_down(MouseButton::Left, click(cx, move |this| this.preset_action(PresetAction::Use, Some(area), used.clone()))))
                .child(div().id(("preset-rm", index)).flex_none().p_1().rounded_sm().cursor_pointer().hover(|d| d.bg(rgb(SELECTED))).tooltip(crate::tooltip::tip("Remove this preset")).children(self.symbol("trash", 12., DIM))
                    .on_mouse_down(MouseButton::Left, click(cx, move |this| this.preset_action(PresetAction::Rm, Some(area), removed.clone())))));
        }
        let editing = self.settings_edit == Some(SettingsEdit::PresetName(topic));
        let name = self.preset_name.clone();
        let field = text_field(&name, "New preset name", editing.then(|| self.field_element(&super::fields::FieldId::PresetName(topic), &name)), false, false, click(cx, move |this| {
            this.settings_edit = Some(SettingsEdit::PresetName(topic));
        }));
        rows = rows.child(div().flex().items_center().gap_2().px_3().py_2().child(field)
            .child(div().id("preset-save").flex_none().p_1().rounded_sm().cursor_pointer().hover(|d| d.bg(rgb(SELECTED))).tooltip(crate::tooltip::tip("Save these settings as a preset")).children(self.symbol("plus", 13., TEXT))
                .on_mouse_down(MouseButton::Left, click(cx, move |this| this.save_preset(topic)))));
        if let Some(refusal) = &self.preset_refusal {
            rows = rows.child(div().px_3().pb_2().text_xs().text_color(rgb(RED)).child(format!("✗ {refusal}")));
        }
        Some(boxed(rows))
    }

    /// Ask wheeld for its status, for the log shipping, folder access and PATH the General tab shows.
    fn ask_settings_status(&mut self) {
        if self.link != Link::Up {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.status = Some(req);
        self.send(&ClientMsg::Status { req: Some(req) });
    }

    /// Ask for the remote listener and the paired devices; the listener request's id, None while the link is down.
    pub(super) fn ask_remote(&mut self) -> Option<u64> {
        if self.link != Link::Up {
            return None;
        }
        let a = self.settings_req();
        let b = self.settings_req();
        self.send(&ClientMsg::RemoteInfo { req: Some(a) });
        self.send(&ClientMsg::DeviceList { req: Some(b) });
        Some(a)
    }

    pub fn request_pairing_code(&mut self) {
        if self.link != Link::Up {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.pairing = Some(req);
        self.send(&ClientMsg::PairingIssue { req: Some(req) });
    }

    pub fn revoke_device(&mut self, id: &str) {
        if self.link != Link::Up {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.pairing = Some(req);
        self.send(&ClientMsg::DeviceRevoke { req: Some(req), id: id.to_owned() });
    }

    /// Let a revoked tailnet device back in.
    pub fn allow_device(&mut self, id: &str) {
        if self.link != Link::Up {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.pairing = Some(req);
        self.send(&ClientMsg::DeviceAllow { req: Some(req), id: id.to_owned() });
    }

    pub fn set_tailnet(&mut self, enabled: bool) {
        if self.link != Link::Up || !self.server_has("tailnet_set") {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.tailnet = Some(req);
        self.settings.devices.tailnet_refusal = None;
        self.send(&ClientMsg::TailnetSet { req: Some(req), enabled });
    }

    pub(super) fn tailnet_line(&self) -> model::TailnetLine {
        let d = &self.settings.devices;
        model::tailnet_line(&d.tailnet, d.tailnet_refusal.as_deref(), self.server_has("tailnet_set"), self.endpoint.manages(), self.server() == crate::daemon::LOCAL)
    }

    pub(super) fn ask_builtins(&mut self) {
        self.send_builtin("ls", "", |req| ClientMsg::BuiltinLs { req: Some(req) });
    }

    pub fn install_builtin(&mut self, name: &str) {
        let n = name.to_owned();
        self.send_builtin("install", name, move |req| ClientMsg::BuiltinInstall { req: Some(req), name: n });
    }

    pub fn update_builtin(&mut self, name: &str, on_edited: OnEdited) {
        self.settings.builtins.edited = None;
        let n = name.to_owned();
        self.send_builtin("update", name, move |req| ClientMsg::BuiltinUpdate { req: Some(req), name: n, on_edited });
    }

    pub fn remove_builtin(&mut self, name: &str) {
        let n = name.to_owned();
        self.send_builtin("remove", name, move |req| ClientMsg::BuiltinRemove { req: Some(req), name: n });
    }

    fn send_builtin(&mut self, verb: &str, name: &str, make: impl FnOnce(u64) -> ClientMsg) {
        if self.link != Link::Up {
            self.settings.builtins.problem = Some("Not connected to wheeld.".into());
            return;
        }
        self.log(format!("built-in {verb}{}{name}", if name.is_empty() { "" } else { " " }));
        let req = self.settings_req();
        self.settings_reqs.builtins.insert(req, name.to_owned());
        self.settings.builtins.problem = None;
        self.send(&make(req));
    }

    fn ask_guidance(&mut self) {
        if self.link != Link::Up {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.guidance = Some(req);
        self.send(&ClientMsg::GuidanceLs { req: Some(req), agent: Some(self.settings.guidance.preview_agent.clone()) });
    }

    pub fn preview_guidance(&mut self, agent: &str) {
        if self.settings.guidance.preview_agent != agent {
            self.settings.guidance.preview_agent = agent.to_owned();
            self.ask_guidance();
        }
    }

    /// Open in Editor: the server makes the file when it is missing and says where it is.
    pub fn open_guidance_file(&mut self, agent: Option<&str>) {
        if self.link != Link::Up {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.guidance_open.insert(req, !self.hidden);
        self.send(&ClientMsg::GuidancePath { req: Some(req), agent: agent.map(str::to_owned) });
    }

    /// The Open button: the server makes the layer's `wheel.toml` when it is absent, then the
    /// editor opens it (ADR-0020).
    pub fn open_settings_file(&mut self, layer: Layer) {
        if self.link != Link::Up {
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.files.insert(req, layer);
        self.send(&ClientMsg::SettingsFileEnsure { req: Some(req), space: (layer == Layer::Project).then(|| self.settings.project.clone()).flatten(), machine: layer == Layer::Global });
    }

    /// Opens a file for editing in the Mac's default app, and records how; a hidden window
    /// (the check) records the press and starts no editor.
    fn open_file(&mut self, path: &str) {
        if self.hidden {
            self.settings.opened_file = Some((path.to_owned(), "not launched".into()));
            return;
        }
        self.pending_open = Some(path.to_owned());
        self.settings.opened_file = Some((path.to_owned(), "default app".into()));
    }

    /// Ask wheeld for the folders a home field's agent could use and what the field's folder holds.
    pub(super) fn ask_homes(&mut self, field: &Field) {
        let Some(agent) = model::home_agent(&field.key).map(str::to_owned) else { return };
        if self.link != Link::Up {
            return;
        }
        let text = self.settings.text(field);
        let req = self.settings_req();
        self.settings_reqs.homes.insert(req, (field.clone(), text.clone()));
        self.send(&ClientMsg::AgentHomes { req: Some(req), agent, path: Some(text) });
    }

    /// Return in a field: write what was typed into that layer's file, or remove the key from it
    /// when the field was emptied. A field holding what its file sets sends nothing.
    pub fn save_setting(&mut self, field: &Field) {
        if !self.settings.dirty(field) {
            return;
        }
        let Some(text) = self.settings.drafts.get(field).cloned() else { return };
        if text.trim().is_empty() {
            self.clear_setting(field);
        } else {
            self.write_setting(field, &text);
        }
    }

    /// Write `text` into the field's file: a control that already holds its value.
    pub fn write_setting(&mut self, field: &Field, text: &str) {
        let (key, value, space, machine) = (field.key.clone(), text.to_owned(), self.settings.project.clone(), field.layer == Layer::Global);
        self.change_setting(field, |req| ClientMsg::SettingSet { req: Some(req), key, value, space, machine });
    }

    /// Remove the key from that layer's file, so the layer below is in force.
    pub fn clear_setting(&mut self, field: &Field) {
        let (key, space, machine) = (field.key.clone(), self.settings.project.clone(), field.layer == Layer::Global);
        self.change_setting(field, |req| ClientMsg::SettingUnset { req: Some(req), key, space, machine });
    }

    fn change_setting(&mut self, field: &Field, make: impl FnOnce(u64) -> ClientMsg) {
        if self.link != Link::Up {
            self.settings.refused(field, "Not connected to wheeld; your change is still in the field.");
            return;
        }
        let req = self.settings_req();
        self.settings_reqs.changes.insert(req, field.clone());
        self.settings.saving.insert(field.clone());
        self.send(&make(req));
    }

    /// A machine-wide list setting toggled by a checkbox: `status.dots`, `usage.agents`, `usage.labels`.
    pub(super) fn write_machine(&mut self, key: &str, value: String) {
        if self.link != Link::Up {
            return;
        }
        self.send(&ClientMsg::SettingSet { req: None, key: key.to_owned(), value, space: None, machine: true });
    }

    /// Where the `wheel` command stands: the bundled one's `install --status`, run off the UI
    /// thread against the PATH wheeld reported; `install` links it.
    fn run_command_line(&mut self, install: bool) {
        let Some(program) = bundled_wheel() else {
            self.settings.command_line.state = "unavailable".into();
            self.settings.command_line.detail = Some("This build of the app carries no wheel command.".into());
            return;
        };
        if self.settings.command_line.running {
            return;
        }
        self.settings.command_line.running = true;
        let login = self.settings.login_path.as_ref().map(|l| l.path.clone());
        let slot = self.command_line_result.clone();
        std::thread::spawn(move || {
            let mut command = std::process::Command::new(program);
            command.arg("install");
            if !install {
                command.arg("--status");
            }
            if let Some(path) = login {
                command.env("PATH", path);
            }
            let result = match command.output() {
                Ok(out) => {
                    let text = if out.status.success() { out.stdout } else { out.stderr };
                    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&text).trim().to_owned())
                }
                Err(e) => (-1, e.to_string()),
            };
            *slot.lock().unwrap() = Some(result);
        });
    }

    pub fn check_command_line(&mut self) {
        self.run_command_line(false);
    }

    pub fn install_command_line(&mut self) {
        self.run_command_line(true);
    }

    /// Each render: a finished `wheel install` run is read into the model, and a running one
    /// keeps the window redrawing until it ends.
    pub fn poll_settings(&mut self, cx: &mut Context<Self>) {
        self.poll_log_shipping(cx);
        let done = self.command_line_result.lock().unwrap().take();
        if let Some((code, text)) = done {
            let login = self.settings.login_path.clone();
            self.settings.command_line.read(code, &text, login.as_ref());
        }
        if self.settings.command_line.running {
            self.redraw_in(200, cx);
        }
        self.look_for_grant_since_start(cx);
    }

    /// macOS changed the running server's folder access after it started, so a restart applies it.
    /// `server_started` is worked out from each `status`'s uptime, so it drifts by a second or so.
    pub(super) fn grant_waits_for_restart(&self) -> bool {
        matches!((self.grant_since_start, self.server_started), (Some(seen), Some(started)) if seen.abs_diff(started) < 5_000)
    }

    /// While the local server cannot open a guarded folder, asks the system log whether macOS
    /// recorded a change to its access after it started. A look over a long uptime takes seconds,
    /// so one runs at a time, 10 s after the last one ended, and the answer clears once the folders
    /// open or the server restarts.
    fn look_for_grant_since_start(&mut self, cx: &mut Context<Self>) {
        let done = self.grant_look.lock().unwrap().take();
        if let Some((started, changed)) = done {
            self.grant_looked_at = Some(now_ms());
            let seen = changed.then_some(started);
            if seen.is_some() != self.grant_since_start.is_some() {
                self.log(format!("folder access: macOS changed the server's access since it started: {changed}"));
            }
            self.grant_since_start = seen;
        }
        if self.grant_since_start.is_some() && !self.grant_waits_for_restart() {
            self.grant_since_start = None;
            self.grant_looked_at = None;
        }
        let denied = self.on_local_server() && self.settings.host.as_ref().is_some_and(|h| h.folders.iter().any(|f| !f.allowed && !f.waiting));
        if !denied {
            self.grant_since_start = None;
            return;
        }
        // The thread holds the other reference to the slot until it ends.
        if std::sync::Arc::strong_count(&self.grant_look) > 1 {
            self.redraw_in(500, cx);
            return;
        }
        let now = now_ms();
        if self.grant_since_start.is_some() || self.grant_looked_at.is_some_and(|at| now.saturating_sub(at) < 10_000) {
            return;
        }
        let id = super::server::with(|s| s.control.service().map(|s| s.label.clone())).flatten();
        let (Some(started), Some(id)) = (self.server_started, id) else { return };
        let args = model::grant_log_args(&id, now.saturating_sub(started) / 1000 + 1);
        let slot = self.grant_look.clone();
        std::thread::spawn(move || {
            let changed = std::process::Command::new("/usr/bin/log").args(args).stderr(std::process::Stdio::null()).output().is_ok_and(|out| model::grant_changed(&String::from_utf8_lossy(&out.stdout)));
            *slot.lock().unwrap() = Some((started, changed));
        });
        self.redraw_in(500, cx);
    }

    /// Redraw the window after `ms`, once: the countdown and the running command have no event
    /// of their own. A timer already armed is left alone.
    #[track_caller]
    pub(super) fn redraw_in(&mut self, ms: u64, cx: &mut Context<Self>) {
        let asker = std::panic::Location::caller();
        // A timer already due sooner covers this one; a sooner ask arms another timer beside it.
        let due = now_ms() + ms;
        if self.redraw_due.is_some_and(|armed| armed <= due) {
            return;
        }
        self.redraw_due = Some(due);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(ms)).await;
            let _ = this.update(cx, |client, cx| {
                if client.redraw_due == Some(due) {
                    client.redraw_due = None;
                }
                // The server's window and countdown run on this timer, not only on a draw: an
                // occluded or hidden window still rolls back on time.
                client.tick_server(cx);
                let id = cx.entity_id();
                cx.notify_at(id, asker);
            });
        })
        .detach();
    }

    // Replies

    /// A reply the window asked for; false when it answers none of its requests.
    pub fn on_settings_reply(&mut self, message: &ServerMsg) -> bool {
        match message {
            // As AppModel.receivedSettings: our listing replaces the rows; the answer to our
            // change clears its field and, when resolved for our project, replaces the rows; a
            // broadcast (another client's write) replaces them when resolved for the space shown,
            // else the open window asks again for its own.
            ServerMsg::Settings { req, space, settings } => {
                if req.is_some() && *req == self.settings_reqs.list {
                    self.settings_reqs.list = None;
                    self.settings.show(settings.clone(), space.clone());
                    self.ask_presets();
                    return true;
                }
                if let Some(field) = req.and_then(|r| self.settings_reqs.changes.remove(&r)) {
                    self.settings.changed(&field);
                    if *space == self.settings.project {
                        self.settings.show(settings.clone(), space.clone());
                    }
                    // Which presets match follows the value just written.
                    self.ask_presets();
                    return true;
                }
                if req.is_none() {
                    if *space == self.settings.space && self.settings.loaded {
                        self.settings.show(settings.clone(), space.clone());
                    } else if self.settings_live() && self.settings_reqs.list.is_none() {
                        self.ask_settings();
                    }
                    if self.settings_live() {
                        self.ask_presets();
                    }
                }
                false
            }
            ServerMsg::Presets { req, presets } => {
                if Some(*req) == self.settings_reqs.presets {
                    self.settings_reqs.presets = None;
                    self.presets = presets.clone();
                    if self.settings_reqs.preset_save.take() == Some(*req) {
                        self.preset_name.clear();
                    }
                    return true;
                }
                false
            }
            ServerMsg::Error { req: Some(req), message, .. } => {
                if Some(*req) == self.settings_reqs.list {
                    self.settings_reqs.list = None;
                    self.settings.list_failed(message);
                } else if Some(*req) == self.settings_reqs.presets {
                    self.settings_reqs.presets = None;
                    self.settings_reqs.preset_save = None;
                    self.preset_refusal = Some(message.clone());
                    // Another client may have removed what was pressed.
                    self.ask_presets();
                } else if let Some(field) = self.settings_reqs.changes.remove(req) {
                    self.settings.refused(&field, message);
                } else if let Some(name) = self.settings_reqs.builtins.remove(req) {
                    self.log(format!("built-in {} refused: {message}", if name.is_empty() { "ls" } else { &name }));
                    self.settings.builtins.problem = Some(message.clone());
                    self.settings.builtins.loaded = true;
                } else if Some(*req) == self.settings_reqs.guidance {
                    self.settings_reqs.guidance = None;
                    self.settings.guidance.error = Some(message.clone());
                } else if self.settings_reqs.guidance_open.remove(req).is_some() {
                    self.settings.guidance.error = Some(message.clone());
                } else if Some(*req) == self.settings_reqs.tailnet {
                    self.settings_reqs.tailnet = None;
                    self.log(format!("tailnet refused: {message}"));
                    self.settings.devices.tailnet_refusal = Some(message.clone());
                } else if Some(*req) == self.settings_reqs.pairing {
                    self.settings_reqs.pairing = None;
                    self.settings.devices.code_problem = Some(message.clone());
                    // A copy that asked for this code gets none: the next code is not its.
                    self.pairing.copy_pending = false;
                } else if Some(*req) == self.settings_reqs.status {
                    self.settings_reqs.status = None;
                } else if !(self.settings_reqs.homes.remove(req).is_some() || self.settings_reqs.files.remove(req).is_some()) {
                    return false;
                }
                true
            }
            ServerMsg::Ok { req } => {
                if let Some(layer) = self.settings_reqs.files.remove(req) {
                    if let Some(path) = self.settings.file(layer) {
                        self.open_file(&path);
                    }
                    return true;
                }
                false
            }
            ServerMsg::AgentHomes { req, homes, checked, .. } => {
                let Some((field, text)) = self.settings_reqs.homes.remove(req) else { return false };
                if let Some(agent) = model::home_agent(&field.key) {
                    self.settings.home_lists.insert(agent.to_owned(), homes.clone());
                }
                if self.settings.text(&field) == text {
                    match checked {
                        Some(home) => self.settings.home_checks.insert(field, home.clone()),
                        None => self.settings.home_checks.remove(&field),
                    };
                }
                true
            }
            ServerMsg::Builtins { req, builtins } => {
                if self.settings_reqs.builtins.remove(req).is_none() {
                    return false;
                }
                self.settings.builtins.builtins = builtins.clone();
                self.settings.builtins.loaded = true;
                true
            }
            ServerMsg::BuiltinEdited { req, name, edited } => {
                if self.settings_reqs.builtins.remove(req).is_none() {
                    return false;
                }
                self.log(format!("built-in {name}: update stopped on edited files {}", edited.iter().map(|f| f.path.as_str()).collect::<Vec<_>>().join(", ")));
                self.settings.builtins.edited = Some((name.clone(), edited.clone()));
                true
            }
            ServerMsg::Guidance { req, brief, given, files, .. } => {
                if Some(*req) != self.settings_reqs.guidance {
                    return false;
                }
                self.settings_reqs.guidance = None;
                self.settings.guidance.received(brief.clone(), given.clone(), files.clone());
                true
            }
            ServerMsg::GuidancePath { req, path } => {
                let Some(launch) = self.settings_reqs.guidance_open.remove(req) else { return false };
                if launch {
                    self.pending_open = Some(path.clone());
                    self.settings.opened_file = Some((path.clone(), "default app".into()));
                } else {
                    self.settings.opened_file = Some((path.clone(), "not launched".into()));
                }
                true
            }
            ServerMsg::TailnetChanged { tailnet } => {
                self.log(format!("tailnet: {:?}", tailnet.state));
                self.settings.devices.tailnet = tailnet.clone();
                self.settings.devices.tailnet_refusal = None;
                true
            }
            ServerMsg::Remote { req, listen, addresses, port, fingerprint, problem, tailnet, .. } => {
                self.settings.devices.tailnet = tailnet.clone();
                self.settings.devices.tailnet_refusal = None;
                self.settings.devices.info = Some(model::Remote { listen: listen.clone(), addresses: addresses.clone(), port: *port, fingerprint: fingerprint.clone(), problem: problem.clone() });
                if self.settings_reqs.pairing_remote == Some(*req) {
                    self.settings_reqs.pairing_remote = None;
                    self.pairing_asked();
                }
                true
            }
            ServerMsg::Devices { devices, .. } | ServerMsg::DevicesChanged { devices } => {
                self.settings.devices.paired = devices.clone();
                true
            }
            ServerMsg::Pairing { req, token, expires_ms } => {
                if Some(*req) != self.settings_reqs.pairing {
                    return false;
                }
                self.settings_reqs.pairing = None;
                self.settings.devices.code = Some((token.clone(), *expires_ms));
                self.settings.devices.code_problem = None;
                self.pairing_code_arrived(token);
                true
            }
            ServerMsg::UsageChanged { board } => {
                self.take_usage_board(board);
                false
            }
            _ => false,
        }
    }

    /// The parts of a `status` reply the window shows.
    pub fn on_settings_status(&mut self, message: &ServerMsg) {
        if let ServerMsg::Status { req, logs, host, shell_integration, login_path, usage_board, .. } = message {
            if req.is_some() && *req == self.settings_reqs.status {
                self.settings_reqs.status = None;
            }
            self.show_log_shipping(logs);
            self.settings.host = Some((**host).clone());
            self.settings.shell_problem = shell_integration.clone();
            self.settings.usage = (**usage_board).clone();
            if self.settings.login_path.as_ref() != Some(login_path) {
                self.settings.login_path = Some(login_path.clone());
                if self.settings_live() && self.settings.command_line.detail.is_some() {
                    self.check_command_line();
                }
            }
        }
    }

    /// The log shipping state as wheeld reported it; a change of state, error or URL is logged,
    /// with any credentials in the URL left out.
    fn show_log_shipping(&mut self, logs: &wheel_proto::LogShipping) {
        let was = self.settings.log_shipping.replace(logs.clone());
        if was.is_some_and(|w| w.state == logs.state && w.error == logs.error && w.url == logs.url) {
            return;
        }
        let url = if logs.url.is_empty() { "no URL".to_owned() } else { model::without_credentials(&logs.url) };
        let error = logs.error.as_ref().map(|e| format!(", error: {e}")).unwrap_or_default();
        self.log(format!("log shipping: {} to {url}, {} bytes waiting{error}", logs.state, logs.waiting_bytes));
    }

    /// A `status` reply to the window's 5 s re-ask: only its log shipping is news. False when it is not one.
    pub fn on_settings_poll(&mut self, message: &ServerMsg) -> bool {
        let ServerMsg::Status { req: Some(req), logs, .. } = message else { return false };
        if self.settings_reqs.status_poll != Some(*req) {
            return false;
        }
        self.settings_reqs.status_poll = None;
        self.show_log_shipping(logs);
        true
    }

    /// While the window is open wheeld is asked for its status every 5 s, since it reports the log
    /// shipping state only there; the loop ends when the window closes.
    fn poll_log_shipping(&mut self, cx: &mut Context<Self>) {
        if self.settings_status_poll {
            return;
        }
        self.settings_status_poll = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
            let open = this.update(cx, |client, cx| {
                if !client.settings_live() {
                    client.settings_status_poll = false;
                    return false;
                }
                if client.link == Link::Up && client.settings_reqs.status_poll.is_none() {
                    let req = client.settings_req();
                    client.settings_reqs.status_poll = Some(req);
                    client.send(&ClientMsg::Status { req: Some(req) });
                }
                cx.notify();
                true
            });
            if !matches!(open, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// `/state`'s `settings`: every key the listing holds as the shown tab's layer sees it, the
    /// log shipping row (null while wheeld is out of reach) and where the window is.
    pub(super) fn settings_json(&self) -> serde_json::Value {
        let s = &self.settings;
        let layer = if s.tab == Tab::Project { Layer::Project } else { Layer::Global };
        let topic = s.tab.topic().or((s.tab == Tab::Project).then_some(s.project_topic));
        // A push URL's user:password never reaches /state, which checks print and save.
        let clean = |v: &str| model::without_credentials(v);
        let rows: Vec<serde_json::Value> = s.settings.iter().map(|info| {
            let field = s.field(layer, &info.key);
            serde_json::json!({
                "key": info.key, "value": clean(&info.value), "origin": info.origin, "default": info.default, "kind": info.kind,
                "machine": info.machine.as_deref().map(clean), "project": info.project.as_deref().map(clean),
                "machine_only": info.machine_only, "problem": info.problem,
                "scope": if layer == Layer::Project { "project" } else { "global" },
                "drawn": s.setting_in(&info.key, layer).is_some() && topic == Some(Topic::of(&info.key)),
                "text": clean(&s.text(&field)), "dirty": s.dirty(&field), "saving": s.saving.contains(&field), "refusal": s.refusals.get(&field),
            })
        }).collect();
        let logs = s.log_shipping.as_ref().filter(|_| self.link == Link::Up).map(|l| serde_json::json!({
            "url": model::without_credentials(&l.url), "state": l.state, "last_ok_ms": l.last_ok_ms, "waiting_bytes": l.waiting_bytes, "error": l.error,
            "title": model::log_shipping_title(Some(l)), "detail": model::log_shipping_detail(Some(l)),
        }));
        let editing = match &self.settings_edit { Some(SettingsEdit::Field(f)) => Some(f.key.clone()), _ => None };
        let line = self.tailnet_line();
        let tailnet = serde_json::json!({"state": line.state, "text": line.text, "button": line.button, "enabled": line.press != model::TailnetPress::Nothing, "turn_off": line.turn_off, "refused": line.refused});
        let devices: Vec<serde_json::Value> = s.devices.paired.iter().map(|d| serde_json::json!({"id": d.id, "name": d.name, "refused": d.refused})).collect();
        serde_json::json!({"tailnet": tailnet, "devices": devices, "open": self.settings_open, "tab": s.tab.id(), "project": s.project, "title": self.settings_title().0,
            "loaded": s.loaded, "space": s.space, "list_error": s.list_error, "editing": editing, "rows": rows, "logs": logs, "presets": serde_json::to_value(&self.presets).unwrap_or_default()})
    }

    /// `/state`'s `builtins`: Settings › Artifacts' rows, the edited-files sheet and the last refusal.
    pub(super) fn builtins_json(&self) -> serde_json::Value {
        let b = &self.settings.builtins;
        let action = |x: &wheel_proto::BuiltinInfo| match model::builtin_action(x) {
            BuiltinAction::Install => "install",
            BuiltinAction::Update => "update",
            BuiltinAction::Restore => "restore",
            BuiltinAction::UpToDate => "up_to_date",
        };
        serde_json::json!({
            "loaded": b.loaded, "problem": b.problem,
            "rows": b.builtins.iter().map(|x| serde_json::json!({"name": x.name, "shipped_version": x.shipped_version, "installed_version": x.installed_version, "edited_files": x.edited_files, "action": action(x)})).collect::<Vec<_>>(),
            "edited": b.edited.as_ref().map(|(name, files)| serde_json::json!({"name": name, "files": files.iter().map(|f| serde_json::json!({"path": f.path, "diff": f.diff})).collect::<Vec<_>>()})),
        })
    }

    /// A new connection: answers to the old one's requests never come, and the lists are asked again.
    pub fn settings_reconnected(&mut self) {
        // The menu bar's pairing ask made before the link first came up goes out now; one whose
        // request the old connection carried is dropped with it.
        let unsent = self.pairing.show_asked && self.settings_reqs.pairing_remote.is_none();
        if !unsent {
            self.pairing.show_asked = false;
        }
        self.settings_reqs = SettingsReqs::default();
        self.settings.forget_requests();
        // Another connection, maybe to another host: what was refused or reported on the old one is not its.
        self.settings.devices.tailnet = Default::default();
        self.settings.devices.tailnet_refusal = None;
        self.settings_pane_asked = self.settings_in_pane().then(|| self.space_id.clone());
        if self.settings_live() {
            self.ask_settings();
            self.ask_settings_status();
            self.ask_remote();
        }
        if self.pairing.show_asked {
            self.settings_reqs.pairing_remote = self.ask_remote();
        }
    }

    // Keys and the pointer

    /// Start editing a field: the keyboard types into it, and wheeld is asked about its folder
    /// when it is an agent's home.
    pub fn edit_setting(&mut self, field: Field) {
        if self.settings_edit != Some(SettingsEdit::Field(field.clone())) {
            self.settings_edit = Some(SettingsEdit::Field(field.clone()));
            self.ask_homes(&field);
        }
    }

    /// The window's keys the field and the search leave to it: Esc puts a field back then closes
    /// the window, Return saves the field.
    fn settings_key(&mut self, key: &str) {
        match self.settings_edit.clone() {
            Some(SettingsEdit::Field(field)) => match key {
                "escape" => {
                    self.settings.revert(&field);
                    self.settings_edit = None;
                }
                "enter" => {
                    self.save_setting(&field);
                    self.settings_edit = None;
                }
                _ => {}
            },
            Some(SettingsEdit::PresetName(topic)) => match key {
                "escape" => self.settings_edit = None,
                "enter" => self.save_preset(topic),
                _ => {}
            },
            Some(SettingsEdit::Filter) => {
                if key == "escape" && !self.settings_query.is_empty() {
                    self.settings_query.clear();
                } else if matches!(key, "escape" | "enter") {
                    self.settings_edit = None;
                }
            }
            Some(SettingsEdit::Shortcut(slot)) => match key {
                "escape" => self.settings_edit = None,
                "enter" => self.choose_first_shortcut(slot),
                _ => {}
            },
            Some(SettingsEdit::HostAddress) => match key {
                // Esc clears the field; on an empty one it closes the window.
                "escape" if self.add_host.is_empty() => self.close_settings(),
                "escape" => self.cancel_add_host(),
                "enter" => self.commit_add_host(),
                _ => {}
            },
            Some(SettingsEdit::Search(_)) => {
                if matches!(key, "escape" | "enter") {
                    self.settings_edit = None;
                }
            }
            None => {
                if key == "escape" {
                    self.close_settings();
                }
            }
        }
    }

    /// The focused pane of this window shows the settings.
    fn settings_pane_focused(&self) -> bool {
        self.layers().iter().any(|l| l.leaves.iter().any(|p| p.leaf.kind == "settings" && Some(&p.leaf.id) == self.focus.current.as_ref()))
    }

    /// The input the focused settings pane is editing, which takes the keyboard.
    pub(super) fn settings_pane_input(&self) -> Option<gpui::Entity<InputState>> {
        if self.settings_edit.is_none() || self.settings_confirmation.is_some() || !self.settings_pane_focused() {
            return None;
        }
        self.settings_fields().first().and_then(|(id, _, _)| self.fields.get(id)).map(|f| f.input.clone())
    }

    /// A key the focused settings pane answers: Return and Escape for its field or confirmation.
    /// `Some(false)` leaves an editing key to the field.
    pub(super) fn settings_pane_key(&mut self, key: &gpui::Keystroke) -> Option<bool> {
        if !self.settings_pane_focused() {
            return None;
        }
        let editing = self.settings_edit.is_some();
        if editing && super::fields::edits_text(key) {
            return Some(false);
        }
        if key.modifiers.platform || key.modifiers.control || !matches!(key.key.as_str(), "escape" | "enter") {
            return None;
        }
        if self.settings_confirmation.is_some() {
            self.answer_settings_confirmation(key.key == "enter");
        } else if self.settings.builtins.edited.is_some() && key.key == "escape" {
            self.settings.builtins.edited = None;
        } else if editing {
            self.settings_key(&key.key);
        } else {
            return None;
        }
        Some(true)
    }

    /// A topic control's write: a switch, a choice, a number, an ordered list.
    pub fn write_control(&mut self, field: &Field, value: String) {
        let shown = self.settings.stored(field).unwrap_or_else(|| self.settings.inherited(field));
        if value != shown || self.settings.stored(field).is_none() {
            self.write_setting(field, &value);
        }
    }

    /// The QR modules for `text`, drawn by CoreImage and kept while the text holds.
    pub fn qr_rows(&mut self, text: &str) -> Vec<String> {
        if let Some((t, rows)) = &self.qr_cache
            && t == text
        {
            return rows.clone();
        }
        let rows = crate::appkit::images::qr_rows(text);
        if !rows.is_empty() {
            self.qr_cache = Some((text.to_owned(), rows.clone()));
        }
        rows
    }

    // Drawing

    /// Whether a pane of this window shows the settings.
    fn settings_in_pane(&self) -> bool {
        self.layers().iter().any(|l| l.leaves.iter().any(|p| p.leaf.kind == "settings"))
    }

    /// Whether settings are on screen at all, in their window or in a pane.
    fn settings_live(&self) -> bool {
        self.settings_open || self.settings_in_pane()
    }

    /// Ask for what the page draws once, when the first settings pane comes on screen.
    pub(super) fn sync_settings_pane(&mut self) {
        // The settings window keeps the project it was opened on, so a pane takes over after it closes.
        let shown = (self.settings_in_pane() && self.link == Link::Up && !self.settings_open).then(|| self.space_id.clone());
        if shown.is_some() && self.settings_pane_asked != shown {
            self.settings.project = self.space_id.clone().or_else(|| self.spaces.first().map(|s| s.id.clone()));
            self.settings_edit = None;
            self.ask_settings();
            self.ask_settings_status();
            self.ask_remote();
            self.check_command_line();
            if self.settings.tab == Tab::Connections {
                self.look_for_hosts();
            }
        }
        self.settings_pane_asked = shown;
    }

    /// The settings in a pane `width` points wide.
    pub(super) fn settings_pane(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        self.settings_page(window, SettingsPlace::Pane { width }, cx)
    }

    fn settings_page(&mut self, window: &mut Window, place: SettingsPlace<'_>, cx: &mut Context<Self>) -> gpui::Div {
        use super::fields::FieldId;
        self.sync_settings_fields(window, cx);
        // The window holds its own keys; a pane's go through `wanted_input` with the other panes'.
        let focus = match place {
            SettingsPlace::Window(focus) => Some(focus),
            SettingsPlace::Pane { .. } => None,
        };
        let narrow = matches!(place, SettingsPlace::Pane { width, .. } if width < NARROW_PANE);
        if focus.is_some() && let Some((id, _, _)) = self.settings_fields().first()
            && *id != FieldId::SettingsFilter
            && let Some(field) = self.fields.get(id)
        {
            let input = field.input.read(cx).focus_handle(cx);
            if !input.is_focused(window) {
                // After this draw, so the new input hears it and starts its caret (see `render`).
                window.defer(cx, move |window, cx| input.focus(window, cx));
            }
        } else if let Some(focus) = focus && self.focused_input(window, cx).is_none() && !focus.is_focused(window) {
            // A section switch can remove the focused field. Put focus on the
            // window so Escape and the window shortcuts still have a target.
            focus.focus(window, cx);
        }

        let search = self.fields[&FieldId::SettingsFilter].input.clone();
        let search_focus = search.read(cx).focus_handle(cx);
        use crate::racks::settings_tile as tile;
        let mut nav = div().flex().flex_col().gap_1();
        for tab in Tab::ALL {
            let (icon, tint) = match tab {
                Tab::General => ("gearshape", tile::GENERAL),
                Tab::Interface => ("macwindow", tile::INTERFACE),
                Tab::Agents => ("sparkles", tile::AGENTS),
                Tab::Usage => ("chart.bar", tile::USAGE),
                Tab::Keys => ("command", tile::KEYS),
                Tab::Chat => ("bubble.left", tile::CHAT),
                Tab::Terminal => ("terminal", tile::TERMINAL),
                Tab::Artifacts => ("shippingbox", tile::ARTIFACTS),
                Tab::Guidance => ("book", tile::GUIDANCE),
                Tab::Project => ("folder", tile::PROJECT),
                Tab::Speech => ("waveform", tile::SPEECH),
                Tab::Connections => ("point.3.connected.trianglepath.dotted", tile::CONNECTIONS),
                Tab::Devices => ("desktopcomputer", tile::DEVICES),
            };
            let active = self.settings.tab == tab && self.settings_query.trim().is_empty();
            if matches!(tab, Tab::Agents | Tab::Artifacts | Tab::Speech) {
                nav = nav.child(div().mx_2().my_1().child(divider()));
            }
            nav = nav.child(div().id(tab.id()).flex().gap_2().items_center().px_2().py_1().rounded_md()
                .cursor_pointer().hover(|d| d.bg(rgb(BOX)))
                .when(active, |d| d.bg(rgb(SELECTED)).font_weight(FontWeight::SEMIBOLD))
                .child(div().size(px(23.)).rounded_md().bg(rgb(tint)).flex().items_center().justify_center()
                    .children(self.symbol(icon, 13., tile::ICON)))
                .children((!narrow).then(|| if tab == Tab::Keys { "Shortcuts" } else { tab.title() }))
                .when(narrow, |d| d.tooltip(crate::tooltip::tip(tab.title())))
                .on_mouse_down(MouseButton::Left, click(cx, move |this| this.settings_tab(tab))));
        }
        let sidebar = div().w(px(if narrow { 48. } else { 216. })).flex_none().h_full().flex().flex_col().bg(rgb(PANEL))
            .border_r_1().border_color(rgb(LINE)).p(px(if narrow { 6. } else { 12. })).gap_3()
            .children((!narrow).then(|| div().flex().items_center().gap_2().bg(rgb(BOX)).border_1().border_color(rgb(LINE)).rounded_md().px_2()
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                    this.settings_edit = Some(SettingsEdit::Filter);
                    search_focus.focus(window, cx);
                    cx.notify();
                }))
                .children(self.symbol("magnifyingglass", 13., DIM))
                .child(div().flex_1().min_w_0().child(Input::new(&search).appearance(false).p_0()))
                .children((!self.settings_query.is_empty()).then(|| {
                    div().flex_none().cursor_pointer().text_color(rgb(DIM)).child("×")
                        .on_mouse_down(MouseButton::Left, click(cx, |this| this.settings_query.clear()))
                }))))
            .child(div().id("settings-sidebar").flex_1().min_h_0().overflow_y_scroll().child(nav));
        let searching = !self.settings_query.trim().is_empty();
        let page = if searching {
            self.settings_search_results(cx)
        } else {
            match self.settings.tab {
                Tab::General | Tab::Agents | Tab::Usage | Tab::Keys => self.topic_page(self.settings.tab.topic().unwrap(), cx),
                Tab::Interface => div().flex().flex_col().gap_4().child(self.interface_font_section(cx)).child(self.views_box(cx)).child(self.pane_header_box(cx)).child(self.view_button_box(cx)),
                Tab::Chat | Tab::Terminal => self.chat_like_page(self.settings.tab.topic().unwrap(), cx),
                Tab::Artifacts => self.builtins_page(cx),
                Tab::Guidance => self.guidance_page(cx),
                Tab::Project => self.project_page(cx),
                Tab::Speech => self.speech_page(cx),
                Tab::Connections => self.connections_page(cx),
                Tab::Devices => self.devices_page(cx),
            }
        };
        let heading = match (searching, self.settings.tab) {
            (true, _) => "Search Results",
            (false, Tab::Keys) => "Shortcuts",
            (false, tab) => tab.title(),
        };
        let mut root = div().size_full().relative().flex().bg(rgb(crate::racks::BG_PANE)).text_color(rgb(TEXT)).text_sm()
            .when_some(focus, |d, focus| d.track_focus(focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if this.settings_window_key(&e.keystroke, window, cx) {
                        this.sync_settings_window(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                })))
            .on_action(|_: &crate::main_menu::Cut, window, cx| window.dispatch_action(Box::new(gpui_component::input::Cut), cx))
            .on_action(|_: &crate::main_menu::Copy, window, cx| window.dispatch_action(Box::new(gpui_component::input::Copy), cx))
            .on_action(|_: &crate::main_menu::Paste, window, cx| window.dispatch_action(Box::new(gpui_component::input::Paste), cx))
            .on_action(|_: &crate::main_menu::SelectAll, window, cx| window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx))
            .on_action(|_: &crate::main_menu::Undo, window, cx| window.dispatch_action(Box::new(gpui_component::input::Undo), cx))
            .on_action(|_: &crate::main_menu::Redo, window, cx| window.dispatch_action(Box::new(gpui_component::input::Redo), cx))
            .child(sidebar)
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(div().px_6().py_3().border_b_1().border_color(rgb(LINE)).text_lg().font_weight(FontWeight::SEMIBOLD).child(heading))
                .child(div().id("settings-page").overflow_y_scroll().track_scroll(if focus.is_some() { &self.settings_scroll } else { &self.settings_pane_scroll }).flex_1().min_h_0().px_6().py_4().child(page)));
        if let Some((name, files)) = self.settings.builtins.edited.clone() {
            root = root.child(self.edited_sheet(&name, &files, cx));
        }
        if let Some(c) = &self.settings_confirmation {
            let size = window.viewport_size();
            let overlay = super::commands::confirmation_overlay(c, vec![], size.width.into(), size.height.into(), Client::answer_settings_confirmation, cx);
            root = root.child(gpui::deferred(gpui::anchored().position(gpui::Point::default()).child(overlay)));
        }
        root
    }

    fn settings_window_key(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use super::fields::FieldId;
        if key.modifiers.platform {
            match key.key.as_str() {
                "w" => self.close_settings(),
                "f" => {
                    self.settings_edit = None;
                    if let Some(field) = self.fields.get(&FieldId::SettingsFilter) {
                        field.input.read(cx).focus_handle(cx).focus(window, cx);
                    }
                }
                _ => return false,
            }
            return true;
        }
        if !matches!(key.key.as_str(), "escape" | "enter") {
            return false;
        }
        if self.settings_confirmation.is_some() {
            self.answer_settings_confirmation(key.key == "enter");
        } else if self.settings.builtins.edited.is_some() && key.key == "escape" {
            self.settings.builtins.edited = None;
        } else if let Some(input) = self.focused_input(window, cx) {
            self.catch_up_field(&input, cx);
            if self.settings_edit.as_ref().is_some_and(|e| *e != SettingsEdit::Filter) {
                self.settings_key(&key.key);
            } else if key.key == "escape" {
                if self.settings_query.is_empty() {
                    self.close_settings();
                } else {
                    self.settings_query.clear();
                }
            } else {
                return false;
            }
        } else {
            self.settings_key(&key.key);
        }
        true
    }

    fn answer_settings_confirmation(&mut self, yes: bool) {
        if let Some(confirmation) = self.settings_confirmation.take()
            && yes
        {
            self.run_pending(confirmation.run);
        }
    }

    fn settings_search_results(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let words: Vec<String> = self.settings_query.split_whitespace().map(str::to_lowercase).collect();
        let matches = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        let mut results = div().flex().flex_col().gap_4();
        let mut found = false;
        for (tab, keywords) in [
            (Tab::General, "launch restore windows at launch dock badge permissions server restart command line folder access"),
            (Tab::Interface, "font text size preset views pins title row pane header split interface layout buttons"),
            (Tab::Agents, "agent homes"),
            (Tab::Usage, "usage labels agents"),
            (Tab::Keys, "shortcuts keyboard key bindings keymap"),
            (Tab::Chat, "chat code"),
            (Tab::Terminal, "terminal"),
            (Tab::Artifacts, "built-in artifacts install update remove"),
            (Tab::Guidance, "guidance instructions"),
            (Tab::Project, "project space wheel.toml"),
            (Tab::Speech, "speech dictation voice synthesis microphone models narrator model Claude Codex"),
            (Tab::Connections, "connections servers hosts remote reconnect disable remove add connected"),
            (Tab::Devices, "devices pairing tailnet remote network"),
        ] {
            let settings: Vec<_> = tab.topic().into_iter().flat_map(|topic| self.settings.settings_in(Layer::Global, topic))
                .filter(|s| matches(&format!("{} {} {}", model::topic_title(&s.key), s.key, s.help)))
                .cloned().collect();
            let restore = tab == Tab::General && matches("restore windows at launch");
            let dock = tab == Tab::General && matches("badge Dock icon unseen agent permission requests");
            let shortcuts = tab == Tab::General && matches("new pane shortcuts empty pane picker tiles");
            if settings.is_empty() && !restore && !dock && !shortcuts && !matches(&format!("{} {keywords}", tab.title())) {
                continue;
            }
            found = true;
            let mut section = div().flex().flex_col()
                .child(div().flex().items_center().justify_between().px_3().py_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tab.title()))
                    .child(button("Open Section", click(cx, move |this| this.settings_tab(tab)))));
            if restore {
                section = section.child(divider()).child(self.restore_windows_row(cx));
            }
            if dock {
                section = section.child(divider()).child(self.dock_badge_row(cx));
            }
            if shortcuts {
                section = section.child(divider()).child(self.shortcuts_box(cx));
            }
            for setting in settings {
                let field = self.settings.field(Layer::Global, &setting.key);
                section = section.child(divider()).child(self.topic_row(&setting, field, cx));
            }
            results = results.child(boxed(section));
        }
        if found { results } else { notice("No matching settings", Some("Try a shorter search or a section name.")) }
    }

    /// The rows, or why there are none: the daemon is out of reach, refused the list, or has not
    /// answered yet; above them where the layer's file is and a button that opens it.
    fn content(&mut self, layer: Layer, form: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        match &self.link {
            Link::Up => {}
            Link::Down(_) if self.server_restart().blocks() => return notice("Server is restarting", None),
            Link::Down(reason) if reason == crate::daemon::PAIR_AGAIN => return notice(reason, None),
            Link::Down(reason) => return notice(&format!("wheeld unreachable: {reason}. Retrying every 2 seconds."), Some("Settings live in the daemon; they show here once it answers.")),
            Link::Incompatible { .. } => return self.server_box(cx),
            Link::Connecting => return notice("Connecting to wheeld…", Some("Settings live in the daemon; they show here once it answers.")),
        }
        if let Some(error) = &self.settings.list_error {
            return notice(error, None);
        }
        if !self.settings.loaded {
            return notice("Asking wheeld for its settings…", None);
        }
        let mut out = div().flex().flex_col().gap_3();
        if let Some(file) = self.settings.file(layer) {
            out = out.child(div().flex().items_center().gap_2().text_xs().text_color(rgb(DIM))
                .child(div().overflow_hidden().whitespace_nowrap().child(format!("Saved in {}", model::tilde(&file))))
                .child(button("Open", click(cx, move |this| {
                    this.open_settings_file(layer);
                }))));
        }
        out.child(form)
    }

    /// One topic of this machine's settings as a page of its own.
    fn topic_page(&mut self, topic: Topic, cx: &mut Context<Self>) -> gpui::Div {
        let form = self.settings_form(Layer::Global, topic, cx);
        let content = self.content(Layer::Global, form, cx);
        // This Mac's preferences are available while wheeld is disconnected.
        if topic == Topic::General { div().flex().flex_col().gap_4().child(self.windows_box(cx)).child(self.dock_box(cx)).child(self.shortcuts_box(cx)).child(content) } else { content }
    }

    /// Settings › Interface › Views (ADR-0064): how many pins the title row draws, 0 to 8, and the
    /// Pinned and More lists a view is dragged between; the order of Pinned is the pins' order and
    /// their ⌥⌘ keys'. One list for every window of this Mac.
    fn views_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let pins = self.view_pins();
        let offered: Vec<(String, String, String)> = self.modes_offered().into_iter().filter(|(id, _, _)| id != "spaces").collect();
        let counts: Vec<String> = (0..=crate::view_pins::MAX).map(|n| n.to_string()).collect();
        let count = segmented(&counts.iter().enumerate().map(|(n, t)| (t.as_str(), n == pins.count)).collect::<Vec<_>>(), false, cx, |this, n| {
            let pins = this.view_pins();
            this.set_view_pins(crate::view_pins::Pins { count: n, ..pins });
        });
        let mut rows = div().flex().flex_col()
            .child(div().flex().items_center().justify_between().gap_2().px_3().py_2().child("Pinned views in the title row").child(count));
        let row = |this: &Self, mode: &str, detail: Option<&str>, pinned: bool, index: usize, cx: &mut Context<Self>| {
            let (title, icon) = offered.iter().find(|(id, _, _)| id == mode).map_or((mode.to_owned(), "questionmark.square.dashed".to_owned()), |(_, t, i)| (t.clone(), i.clone()));
            let drag = PinDrag { mode: mode.to_owned(), title: title.clone() };
            div().id(gpui::SharedString::from(format!("view-row-{mode}"))).flex().items_center().gap_2().px_3().py_2().cursor_grab()
                .child(div().w(px(20.)).flex().justify_center().children(this.symbol(&icon, 12., TEXT)))
                .child(div().flex_1().child(title))
                .children(detail.map(|d| div().text_xs().text_color(rgb(DIM)).child(d.to_owned())))
                .child(div().text_color(rgb(DIM)).child("≡"))
                .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                .drag_over::<PinDrag>(|style, _, _, _| style.bg(rgb(SELECTED)))
                .on_drop(cx.listener(move |this, d: &PinDrag, _, cx| {
                    this.move_view_pin(&d.mode, pinned, index);
                    cx.notify();
                }))
        };
        // A drop target: a view dropped here goes to place `index` of Pinned, or to More.
        let target = |id: &'static str, text: &'static str, pinned: bool, index: usize, cx: &mut Context<Self>| {
            div().id(id).px_3().py_1().text_xs().text_color(rgb(DIM)).child(text)
                .drag_over::<PinDrag>(|style, _, _, _| style.bg(rgb(SELECTED)))
                .on_drop(cx.listener(move |this, d: &PinDrag, _, cx| {
                    this.move_view_pin(&d.mode, pinned, index);
                    cx.notify();
                }))
        };
        // A drop on a pinned row puts the view before it; the line under the last puts it last.
        rows = rows.child(divider()).child(target("views-pinned", "Pinned", true, 0, cx));
        let all: Vec<String> = offered.iter().map(|(id, _, _)| id.clone()).collect();
        let drawn: Vec<&String> = pins.shown(&all).collect();
        for (index, mode) in pins.modes.iter().enumerate() {
            let detail = if !all.contains(mode) {
                Some("not in this space")
            } else if !drawn.contains(&mode) {
                Some("past the count")
            } else {
                None
            };
            rows = rows.child(row(self, mode, detail, true, index, cx));
        }
        let last = if pins.modes.is_empty() { "Drag a view here to pin it." } else { "Drop here to pin it last." };
        rows = rows.child(target("views-pinned-end", last, true, pins.modes.len(), cx));
        rows = rows.child(divider()).child(target("views-more", "More", false, 0, cx));
        for (mode, _, _) in offered.iter().filter(|(id, _, _)| !pins.modes.contains(id)) {
            rows = rows.child(row(self, mode, None, false, 0, cx));
        }
        rows = rows.child(divider()).child(div().px_3().py_2().text_xs().text_color(rgb(DIM))
            .child("Drag a view between Pinned and More. The first pins take ⌥⌘2 to ⌥⌘9 in order; ⌥⌘1 shows Spaces."));
        titled("Views", boxed(rows))
    }

    /// Settings › Interface › Chat / terminal button: whether the floating switch shows on a pane
    /// with another view, this Mac's own preference (saved.rs).
    fn view_button_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let on = crate::saved::shows_view_button();
        titled("Chat / terminal button", boxed(preference_switch("Show chat / terminal button", "Float a button over the top right of an agent pane or a terminal running an agent that switches it to the other view. The pane menu and ⇧⌘T switch either way.", on,
            cx.listener(move |_, _: &MouseDownEvent, _, cx| {
                crate::saved::set_shows_view_button(!on);
                cx.stop_propagation();
                cx.notify();
            }))))
    }

    /// Settings › Interface › Pane header (PaneHeaderSettings): Reset, and for each control, where
    /// it goes on every pane: the top bar, the ⋯ menu, or nowhere.
    fn pane_header_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::pane_header::{Control, Placement};
        let store = self.header_layout.borrow();
        let changed = !store.choices.is_empty();
        let mut rows = div().flex().flex_col()
            .child(div().flex().items_center().justify_end().gap_2().px_3().py_2()
                .child(button_state("Reset", !changed, click(cx, move |this| {
                    if changed {
                        this.reset_header_layout();
                    }
                }))));
        for control in Control::ALL {
            let now = store.placement(control);
            let icon = self.symbol(control.symbol(), 12., TEXT).unwrap_or_else(|| div().into_any_element());
            let places = segmented(&Placement::ALL.iter().map(|p| (p.title(), *p == now)).collect::<Vec<_>>(), false, cx, move |this, index| {
                this.set_header_placement(control, Placement::ALL[index]);
            });
            rows = rows.child(divider()).child(div().flex().items_center().gap_2().px_3().py_2()
                .child(div().w(px(20.)).flex().justify_center().child(icon))
                .child(div().flex_1().child(control.title()))
                .child(places));
        }
        rows = rows.child(divider()).child(div().px_3().py_2().text_xs().text_color(rgb(DIM))
            .child("Where each icon button of a pane’s header goes. A narrow header moves what does not fit into the ⋯ menu."));
        titled("Pane header", boxed(rows))
    }

    /// The keys the daemon reports for one layer that belong to one topic, grouped into a box per
    /// key prefix, in the daemon's order. This machine's page also carries the topic's rows that
    /// are not settings: the command line, folder access, the status dots, the agents found, the
    /// usage agents and labels, and the keymap table.
    fn settings_form(&mut self, layer: Layer, topic: Topic, cx: &mut Context<Self>) -> gpui::Div {
        let mut form = div().flex().flex_col().gap_4();
        if layer == Layer::Global {
            match topic {
                Topic::General => {
                    if self.restart_waiting() {
                        form = form.child(titled("Server", self.server_box(cx)));
                    }
                    form = form.child(self.command_line_box(cx)).child(self.folder_access_box(cx)).child(self.status_dots_box(cx));
                }
                Topic::Agents => form = form.child(self.agents_box()),
                Topic::Usage => form = form.child(self.usage_agents_box(cx)).child(self.usage_labels_box(cx)),
                _ => {}
            }
        }
        let settings: Vec<wheel_proto::SettingInfo> = self.settings.settings_in(layer, topic).into_iter().filter(|s| s.key != "status.dots").cloned().collect();
        for section in model::grouping(&settings) {
            let mut rows = div().flex().flex_col();
            for (index, setting) in section.settings.iter().enumerate() {
                if index > 0 {
                    rows = rows.child(divider());
                }
                let field = self.settings.field(layer, &setting.key);
                rows = rows.child(self.setting_row(setting, field, cx));
                if layer == Layer::Global && setting.key == "logs.push_url" {
                    rows = rows.child(divider()).child(self.log_shipping_row());
                }
            }
            form = form.child(titled(&section.name, boxed(rows)));
        }
        if layer == Layer::Global && topic == Topic::Keys {
            form = form.child(self.keymap_table());
        }
        form
    }

    /// One key in one layer: its label and field, a clear button when the layer's file sets it,
    /// and under a divider what saving will do or why it was refused, the key's help, any problem
    /// with the file, and the key itself.
    fn setting_row(&mut self, setting: &wheel_proto::SettingInfo, field: Field, cx: &mut Context<Self>) -> gpui::Div {
        let refusal = self.settings.refusals.get(&field).cloned();
        let stored = self.settings.stored(&field);
        let text = self.settings.text(&field);
        let editing = self.settings_edit == Some(SettingsEdit::Field(field.clone()));
        let saving = self.settings.saving.contains(&field);
        let inherited = self.settings.inherited(&field);
        let dirty = self.settings.dirty(&field);
        let help = self.settings.row_help(&field);
        let problem = self.settings.row_problem(&field);
        let scope = match field.layer {
            Layer::Global => "every project".to_owned(),
            Layer::Project => self.spaces.iter().find(|s| Some(&s.id) == self.settings.project.as_ref()).map(|s| s.name.clone()).unwrap_or_else(|| "this project".into()),
        };
        let mut line = div().flex().items_center().gap_3().px_3().py_2()
            .child(div().w(px(96.)).flex_none().overflow_hidden().whitespace_nowrap().child(model::row_label(&setting.key)))
            .child(if setting.step.is_some() {
                let value = stored.clone().unwrap_or_else(|| inherited.clone());
                self.setting_slider(setting, &field, &value, cx)
            } else {
                div().flex_1().flex().child(text_field(&text, &inherited, editing.then(|| self.field_element(&super::fields::FieldId::SettingValue(field.clone()), &text)), refusal.is_some(), saving, click(cx, {
                    let field = field.clone();
                    move |this| this.edit_setting(field.clone())
                })))
            });
        if let Some(agent) = model::home_agent(&setting.key).map(str::to_owned) {
            if let Some(home) = self.settings.home_checks.get(&field) {
                let (glyph, colour, meaning) = model::home_look(home.state);
                line = line.child(div().flex().items_center().gap_1().text_xs().child(div().text_sm().text_color(rgb(colour)).child(glyph)).child(div().text_color(rgb(DIM)).child(meaning)));
            }
            let homes = self.settings.home_lists.get(&agent).cloned().unwrap_or_default();
            if !homes.is_empty() {
                let mut menu = div().flex().flex_col().gap_1().text_xs();
                for home in homes {
                    let (glyph, colour, _) = model::home_look(home.state);
                    let path = home.path.clone();
                    let field = field.clone();
                    menu = menu.child(div().flex().gap_1().cursor_pointer().child(div().text_color(rgb(colour)).child(glyph)).child(model::tilde(&home.path))
                        .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                            this.settings.type_text(&field, &path);
                            this.save_setting(&field);
                        })));
                }
                line = line.child(div().flex_none().child(div().text_xs().text_color(rgb(DIM)).child("found:")).child(menu));
            }
        }
        if stored.is_some() {
            let field_c = field.clone();
            line = line.child(div().px_1().cursor_pointer().text_color(rgb(DIM)).child("⊗")
                .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                    this.clear_setting(&field_c);
                })));
        }
        let mut under = div().flex().flex_col().gap_1().px_3().pt_2().pb_2().text_xs();
        if let Some(refusal) = refusal {
            under = under.child(div().text_color(rgb(RED)).child(format!("✗ {refusal}")));
        } else if dirty {
            under = under.child(div().text_color(rgb(DIM)).child(format!("{} for {scope} · Esc puts it back", if text.trim().is_empty() { "Return clears it" } else { "Return saves" })));
        }
        if let Some(problem) = problem {
            under = under.child(div().text_color(rgb(ORANGE)).child(format!("⚠ {problem}")));
        }
        under = under.child(div().text_color(rgb(DIM)).child(help)).child(div().font_family("Menlo").text_color(rgb(DIM)).child(setting.key.clone()));
        div().flex().flex_col().child(line).child(div().mx_3().h(px(1.)).bg(rgb(LINE))).child(under)
    }

    fn log_shipping_row(&self) -> gpui::Div {
        let logs = self.settings.log_shipping.as_ref();
        let mut col = div().flex().flex_col().gap(px(2.)).child(model::log_shipping_title(logs));
        if let Some(detail) = model::log_shipping_detail(logs) {
            col = col.child(div().text_xs().text_color(rgb(DIM)).child(detail));
        }
        div().flex().items_start().gap_2().px_3().py_2().child(div().text_color(rgb(model::log_shipping_colour(logs))).child("●")).child(col)
    }

    fn command_line_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let c = &self.settings.command_line;
        let installed = c.state == "installed";
        let mut under = div().flex().flex_col().gap_1().px_3().pt_2().pb_2().text_xs();
        if let Some(problem) = &self.settings.shell_problem {
            under = under.child(div().text_color(rgb(ORANGE)).child(format!("⚠ wheeld: {problem}")));
        }
        if let Some(detail) = &c.detail {
            under = under.child(div().font_family("Menlo").text_color(rgb(DIM)).child(detail.clone()));
        }
        under = under.child(div().text_color(rgb(DIM)).child(c.help()));
        let disabled = c.running || c.state == "unavailable";
        let rows = div().flex().flex_col()
            .child(div().flex().items_center().gap_3().px_3().py_2()
                .child(div().w(px(96.)).child("wheel"))
                .child(div().text_color(rgb(if installed { GREEN } else { ORANGE })).child(c.state.clone()))
                .child(div().flex_1())
                .child(button_state(if installed { "Reinstall" } else { "Install" }, disabled, click(cx, move |this| {
                    if !disabled {
                        this.install_command_line();
                    }
                }))))
            .child(div().mx_3().h(px(1.)).bg(rgb(LINE)))
            .child(under);
        titled("Command line", boxed(rows))
    }

    fn folder_access_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut col = div().flex().flex_col().gap_1().px_3().py_2().text_xs();
        match &self.settings.host {
            Some(host) => {
                for folder in &host.folders {
                    let name = folder.path.rsplit('/').next().unwrap_or(&folder.path).to_owned();
                    let (word, colour) = if folder.allowed { ("allowed", GREEN) } else if folder.waiting { ("waiting for permission", ORANGE) } else { ("denied", ORANGE) };
                    col = col.child(div().flex().gap_3().text_sm().child(div().w(px(96.)).child(name)).child(div().text_color(rgb(colour)).child(word)));
                }
                let restartable = super::server::with(|s| s.control.available()).unwrap_or(false);
                if host.folders.iter().any(|f| !f.allowed && !f.waiting) && self.grant_waits_for_restart() && restartable {
                    // A wheeld without the op is restarted by launchd, which ends its terminals.
                    let ends = if self.server_has("server_reexec") { "Terminals keep running; agents restart." } else { "That ends every terminal and agent." };
                    col = col.child(div().text_color(rgb(DIM)).child(format!("Folder access was changed after the server started, and a running server keeps the access it started with. Restart the server to apply it. {ends}")))
                        .child(div().flex().child(button("Restart Server", click(cx, |this| this.restart_server()))));
                } else if host.folders.iter().any(|f| !f.allowed && !f.waiting) {
                    col = col.child(div().text_color(rgb(DIM)).child("Terminals and agents in Wheel get “Operation not permitted” there, because macOS charges their access to the server. Switch Wheel Server on under Privacy & Security › Files & Folders, then restart the server so it picks the grant up:"))
                        .child(div().font_family("Menlo").child(host.exe.clone()));
                }
            }
            None => col = col.child(div().text_color(rgb(DIM)).child("Wheel Server has not said yet.")),
        }
        titled("Folder access", boxed(col))
    }

    /// One checkbox per rank, writing the machine-wide `status.dots`.
    fn status_dots_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows = div().flex().flex_col();
        for (index, rank) in crate::status::RANKS.iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider());
            }
            let on = self.status_dots.contains(rank);
            let title = match *rank {
                "needs_you" => "Needs you",
                "stopped" => "Stopped",
                "working" => "Working",
                "done" => "Done",
                _ => "Idle",
            };
            rows = rows.child(div().flex().items_center().gap_2().px_3().py_2().cursor_pointer().child(checkbox(on)).child(title)
                .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                    let value = model::dots_setting(&this.status_dots, rank);
                    this.write_machine("status.dots", value);
                })));
        }
        rows = rows.child(divider()).child(div().flex().flex_col().gap_1().px_3().py_2().text_xs().text_color(rgb(DIM))
            .child("The statuses that show a dot beside a pane, a space’s sidebar row and its tab.").child(div().font_family("Menlo").child("status.dots")));
        titled("Status dots", boxed(rows))
    }

    /// Each agent pane program, found with its path or missing with why and how to install it.
    fn agents_box(&self) -> gpui::Div {
        let mut rows = div().flex().flex_col();
        let agents = Model::agent_rows(&self.agents);
        if agents.is_empty() {
            rows = rows.child(div().p_3().text_xs().text_color(rgb(DIM)).child("The daemon lists no agents."));
        }
        for (index, (title, command, home, found, right)) in agents.into_iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider());
            }
            let mut right_col = div().flex().flex_col().items_end().text_xs().text_color(rgb(DIM)).child(div().text_sm().text_color(rgb(if found { GREEN } else { ORANGE })).child(if found { "found" } else { "missing" }));
            for line in right {
                right_col = right_col.child(line);
            }
            rows = rows.child(div().flex().items_start().gap_3().px_3().py_2()
                .child(div().flex().flex_col().text_xs().text_color(rgb(DIM)).child(div().text_sm().text_color(rgb(TEXT)).child(title)).child(command).child(home))
                .child(div().flex_1())
                .child(right_col));
        }
        titled("Agents", boxed(rows))
    }

    /// Which coding agents show usage, and why an agent cannot (`usage.agents`).
    fn usage_agents_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows = div().flex().flex_col();
        for (index, agent) in self.settings.usage.agents.iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider());
            }
            let id = agent.id.clone();
            let disabled = !agent.readable && !agent.shown;
            rows = rows.child(div().flex().items_center().gap_2().px_3().py_2().cursor_pointer().child(checkbox(agent.shown)).child(agent.name.clone()).child(div().flex_1())
                .child(div().text_xs().text_color(rgb(DIM)).child(if agent.readable { "readable".to_owned() } else { agent.why.clone().unwrap_or_default() }))
                .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                    if !disabled {
                        let value = model::agents_setting(&this.settings.usage, &id);
                        this.write_machine("usage.agents", value);
                    }
                })));
        }
        if self.settings.usage.agents.is_empty() {
            rows = rows.child(div().p_3().text_xs().text_color(rgb(DIM)).child("wheeld has not listed its usage agents yet."));
        }
        titled("Usage agents", boxed(rows))
    }

    /// Settings › General: Restore windows at launch (WindowsSettings), this Mac's own preference,
    /// kept with the saved windows (saved.rs).
    fn windows_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        titled("Launch", boxed(self.restore_windows_row(cx)))
    }

    fn restore_windows_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let on = crate::saved::restores();
        preference_switch("Restore windows at launch", "Reopen your previous windows when you launch Wheel.", on,
            click(cx, move |_| crate::saved::set_restores(!on)))
    }

    fn dock_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        titled("Dock", boxed(self.dock_badge_row(cx)))
    }

    fn dock_badge_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let on = crate::saved::badges_dock();
        preference_switch("Badge Dock icon", "Show a count of unseen agent permission requests on the Wheel icon.", on,
            cx.listener(move |_, _: &MouseDownEvent, _, cx| {
                crate::saved::set_badges_dock(!on);
                if let Some(menu) = super::menu_bar() {
                    menu.update(cx, |menu, cx| menu.refresh(cx));
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// What the strip prints beside each login's bars (`usage.labels`).
    fn usage_labels_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows = div().flex().flex_col();
        for (index, (id, title)) in model::USAGE_LABELS.iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider());
            }
            let on = self.settings.usage.labels.iter().any(|l| l == id);
            rows = rows.child(div().flex().items_center().gap_2().px_3().py_2().cursor_pointer().child(checkbox(on)).child(*title).child(div().flex_1())
                .child(div().text_xs().text_color(rgb(DIM)).child(if *id == "folder" { "only when an agent has two or more logins" } else { "" }))
                .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                    let value = model::labels_setting(&this.settings.usage, id);
                    this.write_machine("usage.labels", value);
                })));
        }
        titled("Usage labels", boxed(rows))
    }

    /// Under the `keybind` field: what the setting did not apply, then every action with the key
    /// that runs it now, marked where the setting changed it from the built-in one.
    fn keymap_table(&self) -> gpui::Div {
        let mut col = div().flex().flex_col().gap_1();
        for problem in &self.keymap.problems {
            col = col.child(div().text_xs().text_color(rgb(ORANGE)).child(format!("⚠ {problem}")));
        }
        let mut rows = div().flex().flex_col();
        let actions = self.all_actions();
        let defaults = Keymap::new(&crate::actions::defaults(&actions), "");
        for (index, action) in actions.iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider());
            }
            let chord = self.keymap.chords.get(&action.id);
            let changed = chord != defaults.chords.get(&action.id);
            rows = rows.child(div().flex().items_center().gap_3().px_3().py_1()
                .child(div().child(action.title.clone()))
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(DIM)).child(if changed { "set" } else { "" }))
                .child(div().font_family("Menlo").min_w(px(64.)).flex().justify_end().text_color(rgb(if chord.is_some() { TEXT } else { DIM })).child(chord.map(|c| c.symbol()).unwrap_or_else(|| "—".into())))
                .child(div().w(px(150.)).font_family("Menlo").text_xs().text_color(rgb(DIM)).child(action.id.clone())));
        }
        col.child(titled("Actions", boxed(rows)))
    }

    /// The shared sample reply, drawn by the chat's own renderer in the type the rows below set.
    fn type_sample(&mut self, layer: Layer, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        const KEY: &str = "settings-sample";
        const DIR: &str = "/settings-sample";
        self.images.loads.borrow_mut().entry((DIR.to_owned(), wheel_chat::sample::PICTURE.to_owned())).or_insert_with(|| {
            let svg = wheel_chat::sample::chat_sample_picture().into_bytes();
            super::images::Load::Loaded { path: wheel_chat::sample::PICTURE.to_owned(), bytes: svg.len(), image: std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg)), width: 320, height: 140, version: None }
        });
        let project = (layer == Layer::Project).then(|| self.settings.project.clone()).flatten();
        let look = self.chat_types.get(&project).or_else(|| self.chat_types.get(&None)).copied().unwrap_or_default();
        let blocks = markdown::parse(&wheel_chat::marks::reply_markdown(wheel_chat::sample::chat_sample(), String::new()));
        // Nothing in the sample leads anywhere.
        let open_link: wheel_views::chat::OpenLink = std::rc::Rc::new(|_, _, _, _, _| {});
        let mut texts = Texts { agent: KEY.to_owned(), pane: String::new(), row: 0, next: 0, selection: None, hover: None, drawn: &self.drawn, pictures: &self.pictures, kept: None, images: &self.images, diagrams: &self.diagrams, diagram: 0, charts: &self.charts, chart: 0, overlays: vec![], last_layout: None, narrow: false, wraps: &self.wraps, dir: DIR.to_owned(), open_link, body: look.reply_colour(), look, symbols: &self.symbols, raster: crate::appkit::images::symbol };
        let column = super::blocks_el(&blocks, &mut texts, &self.highlights, cx);
        div().id("settings-type-sample").flex_none().max_h(px(360.)).overflow_y_scroll().p_3().rounded_md().border_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).bg(rgb(crate::racks::SURFACE_SHEET))
            .child(super::rem::RemScope::new(px(crate::transcript::chat_rem(look.size))).w_full().font_family(look.family).line_height(gpui::relative(look.line_height as f32)).child(column))
    }

    /// The Chat and Terminal tabs: every key of the topic, drawn from its schema with a control
    /// by kind, over a Machine or a Project file, with a search, a count of what changed, Reset
    /// all and Show wheel.toml (TopicSettings.swift).
    fn chat_like_page(&mut self, topic: Topic, cx: &mut Context<Self>) -> gpui::Div {
        let page = self.settings.page(topic);
        let (layer, show_toml, query) = (page.layer, page.show_toml, page.query.clone());
        let project_name = self.spaces.iter().find(|s| Some(&s.id) == self.settings.project.as_ref()).map(|s| s.name.clone()).unwrap_or_else(|| "none".into());
        let searching = self.settings_edit == Some(SettingsEdit::Search(topic));
        let head = div().flex().items_center().gap_2()
            .child(div().flex_1().child(text_field(&query, "Search settings", searching.then(|| self.field_element(&super::fields::FieldId::SettingsSearch(topic), &query)), false, false, click(cx, move |this| {
                this.settings_edit = Some(SettingsEdit::Search(topic));
            }))))
            .child(segmented(&[("Machine", layer == Layer::Global), (&format!("Project · {project_name}"), layer == Layer::Project)], self.settings.project.is_none(), cx, move |this, index| {
                this.settings.page_mut(topic).layer = if index == 0 { Layer::Global } else { Layer::Project };
            }));
        let matches: Vec<wheel_proto::SettingInfo> = self.settings.topic_rows(topic).into_iter().cloned().collect();
        let body = if matches.is_empty() {
            div().py_6().flex().justify_center().text_color(rgb(DIM)).child(format!("No setting matches “{query}”."))
        } else {
            let mut rows = div().flex().flex_col();
            for (index, setting) in matches.iter().enumerate() {
                if index > 0 {
                    rows = rows.child(divider());
                }
                let field = self.settings.field(layer, &setting.key);
                rows = rows.child(self.topic_row(setting, field, cx));
            }
            boxed(rows)
        };
        let changed: Vec<String> = self.settings.topic_changed(topic).iter().map(|s| s.key.clone()).collect();
        let footer = div().flex().items_center().gap_3().text_xs()
            .child(div().text_color(rgb(DIM)).child(format!("{} changed from the defaults", changed.len())))
            .child(div().flex_1())
            .child(div().flex().items_center().gap_1().cursor_pointer().child(checkbox(show_toml)).child("Show wheel.toml")
                .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                    let p = this.settings.page_mut(topic);
                    p.show_toml = !p.show_toml;
                })))
            .child(button_state("Reset all", changed.is_empty(), click(cx, move |this| {
                for key in &changed {
                    let field = this.settings.field(layer, key);
                    this.clear_setting(&field);
                }
            })));
        let sample = (topic == Topic::Chat).then(|| self.type_sample(layer, cx));
        let mut form = div().flex().flex_col().gap_3().child(head).children(sample).children((layer == Layer::Global).then(|| self.presets_box(topic, cx)).flatten()).child(body).child(footer);
        if show_toml {
            form = form.child(div().p_2().rounded_sm().bg(rgb(crate::racks::BG_PANE)).border_1().border_color(rgb(LINE)).font_family("Menlo").text_xs().child(self.settings.topic_toml(topic)));
        }
        self.content(layer, form, cx)
    }

    /// The app's own font: its presets and keys, or why another machine's window cannot set it.
    fn interface_font_section(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        if !self.on_local_server() {
            return boxed(div().px_3().py_2().text_color(rgb(DIM)).child("The app's font is set on this Mac's server. Switch to it to change it."));
        }
        div().flex().flex_col().gap_4().children(self.presets_box(Topic::Interface, cx)).child(self.interface_font_box(cx))
    }

    /// This machine's `interface.*` keys, as the Chat and Terminal pages draw theirs.
    fn interface_font_box(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let settings: Vec<wheel_proto::SettingInfo> = self.settings.settings_in(Layer::Global, Topic::Interface).into_iter().cloned().collect();
        let mut rows = div().flex().flex_col();
        for (index, setting) in settings.iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider());
            }
            let field = self.settings.field(Layer::Global, &setting.key);
            rows = rows.child(self.topic_row(setting, field, cx));
        }
        boxed(rows)
    }

    /// One key: its title and description, the control for its kind, and where the shown file
    /// sets it, with a reset that removes it from that file.
    fn topic_row(&mut self, setting: &wheel_proto::SettingInfo, field: Field, cx: &mut Context<Self>) -> gpui::Div {
        let stored = self.settings.stored(&field);
        let value = stored.clone().unwrap_or_else(|| self.settings.inherited(&field));
        let layer_name = if field.layer == Layer::Global { "this machine" } else { "this project" };
        let control: gpui::Div = match setting.kind {
            SettingKind::Bool => {
                let on = value == "true";
                let f = field.clone();
                div().cursor_pointer().child(switch(on)).on_mouse_down(MouseButton::Left, click(cx, move |this| {
                    this.write_control(&f, if on { "false".into() } else { "true".into() });
                }))
            }
            SettingKind::Choice => {
                let mut row = div().flex().gap_1().flex_wrap().justify_end();
                for choice in &setting.choices {
                    let (c, f) = (choice.clone(), field.clone());
                    let active = *choice == value;
                    row = row.child(div().px_2().py(px(2.)).rounded_sm().cursor_pointer().text_xs().bg(rgb(if active { SELECTED } else { BOX })).child(choice.clone())
                        .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                            this.write_control(&f, c.clone());
                        })));
                }
                row
            }
            SettingKind::Int if setting.step.is_some() => self.setting_slider(setting, &field, &value, cx),
            SettingKind::Int | SettingKind::Float => {
                let whole = setting.kind == SettingKind::Int;
                let (min, max) = (setting.min, setting.max);
                let editing = self.settings_edit == Some(SettingsEdit::Field(field.clone()));
                let text = self.settings.text(&field);
                let shown = if text.is_empty() && !editing { value.clone() } else { text };
                let step = move |this: &mut Client, f: &Field, delta: f64| {
                    let current = this.settings.stored(f).unwrap_or_else(|| this.settings.inherited(f)).parse::<f64>().unwrap_or(min.unwrap_or(0.));
                    let mut n = current + delta;
                    if let Some(min) = min { n = n.max(min) }
                    if let Some(max) = max { n = n.min(max) }
                    let text = if whole { format!("{}", n.round() as i64) } else { format!("{}", (n * 100.).round() / 100.) };
                    this.write_control(f, text);
                };
                let d = if whole { 1. } else { 0.05 };
                let mut stepper = |label: &str, delta: f64| {
                    let field = field.clone();
                    button(label, click(cx, move |this| step(this, &field, delta)))
                };
                let (minus, plus) = (stepper("−", -d), stepper("+", d));
                let edit = click(cx, {
                    let field = field.clone();
                    move |this| this.edit_setting(field.clone())
                });
                div().flex().items_center().gap_1().child(div().w(px(64.)).child(text_field(&shown, "", editing.then(|| self.field_element(&super::fields::FieldId::SettingValue(field.clone()), &shown)), false, false, edit))).child(minus).child(plus)
            }
            SettingKind::Ordered => {
                let words = setting.choices.clone();
                let on: Vec<String> = value.split(',').map(str::to_owned).filter(|w| words.contains(w)).collect();
                let mut rows: Vec<String> = on.clone();
                rows.extend(words.iter().filter(|w| !on.contains(w)).cloned());
                let mut list = div().flex().flex_col().gap(px(2.)).text_xs();
                for word in rows {
                    let is_on = on.contains(&word);
                    let at = on.iter().position(|w| *w == word);
                    let up = at.filter(|i| *i > 0);
                    let down = at.filter(|i| i + 1 < on.len());
                    let toggled = word.clone();
                    let toggle = write_order(cx, &field, &on, move |l| if is_on { l.retain(|w| *w != toggled) } else { l.push(toggled.clone()) });
                    let move_up = write_order(cx, &field, &on, move |l| if let Some(i) = up { l.swap(i, i - 1) });
                    let move_down = write_order(cx, &field, &on, move |l| if let Some(i) = down { l.swap(i, i + 1) });
                    list = list.child(div().flex().items_center().gap_2()
                        .child(div().cursor_pointer().child(checkbox(is_on)).on_mouse_down(MouseButton::Left, toggle))
                        .child(div().w(px(90.)).child(word))
                        .child(button_state("↑", up.is_none(), move_up))
                        .child(button_state("↓", down.is_none(), move_down)));
                }
                list
            }
            SettingKind::Text => {
                let editing = self.settings_edit == Some(SettingsEdit::Field(field.clone()));
                let text = self.settings.text(&field);
                let shown = if text.is_empty() && !editing { value.clone() } else { text };
                let f = field.clone();
                div().w(px(180.)).child(text_field(&shown, "", editing.then(|| self.field_element(&super::fields::FieldId::SettingValue(field.clone()), &shown)), self.settings.refusals.contains_key(&field), false, click(cx, move |this| {
                    this.edit_setting(f.clone());
                })))
            }
        };
        let f = field.clone();
        let reset = div().px_1().cursor_pointer().text_color(if stored.is_some() { gpui::Hsla::from(rgb(TEXT)) } else { gpui::transparent_black() }).child("↶")
            .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                if this.settings.stored(&f).is_some() {
                    this.clear_setting(&f);
                }
            }));
        let mut col = div().flex().flex_col().gap_1().px_3().py_2()
            .child(div().flex().items_start().gap_3()
                .child(div().flex_1().min_w_0().flex().flex_col().child(div().font_weight(FontWeight::MEDIUM).child(model::topic_title(&setting.key))).child(div().text_xs().text_color(rgb(DIM)).child(setting.help.clone())))
                .child(control)
                .child(reset));
        if stored.is_some() {
            col = col.child(div().text_xs().text_color(rgb(DIM)).child(format!("Set in {layer_name}")));
        }
        if field.layer == Layer::Global && setting.project.is_some() {
            col = col.child(div().text_xs().text_color(rgb(ORANGE)).child("The project sets this too, and its value wins."));
        }
        if let Some(problem) = &setting.problem {
            col = col.child(div().text_xs().text_color(rgb(ORANGE)).child(format!("⚠ {problem}")));
        }
        if let Some(refusal) = self.settings.refusals.get(&field) {
            col = col.child(div().text_xs().text_color(rgb(RED)).child(format!("✗ {refusal}")));
        }
        col
    }

    /// A key with a step: a slider over its bounds with the number beside it, written when the
    /// mouse lets go.
    fn setting_slider(&mut self, setting: &wheel_proto::SettingInfo, field: &Field, value: &str, cx: &mut Context<Self>) -> gpui::Div {
        use gpui_component::slider::{Slider, SliderState};
        let current = value.parse::<f32>().unwrap_or_default();
        if self.settings_sliders.get(field).is_none_or(|s| s.2 != current) {
            let bound = |b: Option<f64>| b.unwrap_or_default() as f32;
            let (min, max, step) = (bound(setting.min), bound(setting.max), bound(setting.step));
            let state = cx.new(|_| SliderState::new().min(min).max(max).step(step).default_value(current));
            let seen = cx.observe(&state, |_, _, cx| cx.notify());
            self.settings_sliders.insert(field.clone(), (state, seen, current));
        }
        let state = self.settings_sliders[field].0.clone();
        let number = state.read(cx).value().start();
        // The same listener for a release over the slider and one outside it.
        macro_rules! release {
            () => {{
                let (field, state) = (field.clone(), state.clone());
                cx.listener(move |this: &mut Self, _: &gpui::MouseUpEvent, _, cx| {
                    let number = state.read(cx).value().start();
                    if number != current {
                        this.write_control(&field, format!("{}", number.round() as i64));
                        cx.notify();
                    }
                })
            }};
        }
        div().flex().items_center().gap_2()
            .child(div().w(px(160.)).child(Slider::new(&state).horizontal().bg(rgb(crate::racks::ACCENT)).text_color(rgb(crate::racks::TEXT_PRIMARY)))
                .on_mouse_up(MouseButton::Left, release!())
                .on_mouse_up_out(MouseButton::Left, release!()))
            .child(div().w(px(64.)).text_right().child(format!("{number:.0} {}", setting.unit.as_deref().unwrap_or(""))))
    }

    /// Settings › Artifacts: one row per built-in with its versions and its one action, and
    /// Remove when it is installed.
    fn builtins_page(&self, cx: &mut Context<Self>) -> gpui::Div {
        let b = &self.settings.builtins;
        let mut col = div().flex().flex_col().gap_2()
            .child(div().text_xs().text_color(rgb(DIM)).child("Pages Wheel ships, installed for every project on this Mac into its artifacts folder. Installed pages are plain files you can edit; an update asks before it changes an edited one."));
        if let Some(problem) = &b.problem {
            col = col.child(div().text_xs().text_color(rgb(ORANGE)).child(format!("⚠ {problem}")));
        }
        if !b.loaded {
            col = col.child(div().text_xs().text_color(rgb(DIM)).child("Asking wheeld for its built-ins…"));
        }
        let mut rows = div().flex().flex_col();
        for (index, builtin) in b.builtins.iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider());
            }
            let name = builtin.name.clone();
            let mut left = div().flex().flex_col().child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone())).child(div().text_xs().text_color(rgb(DIM)).child(model::builtin_versions(builtin)));
            if !builtin.edited_files.is_empty() {
                left = left.child(div().text_xs().text_color(rgb(ORANGE)).child(format!("Edited: {}", builtin.edited_files.join(", "))));
            }
            let mut row = div().flex().items_center().gap_2().px_3().py_2().child(left).child(div().flex_1());
            let action = model::builtin_action(builtin);
            let n = name.clone();
            match action {
                BuiltinAction::Install => row = row.child(button("Install", click(cx, move |this| { this.install_builtin(&n); }))),
                BuiltinAction::Update => row = row.child(button("Update", click(cx, move |this| { this.update_builtin(&n, OnEdited::Ask); }))),
                BuiltinAction::Restore => row = row.child(button("Restore…", click(cx, move |this| { this.update_builtin(&n, OnEdited::Ask); }))),
                BuiltinAction::UpToDate => {}
            }
            if builtin.installed_version.is_some() {
                let (n, edited) = (name.clone(), builtin.edited_files.clone());
                row = row.child(button("Remove", click(cx, move |this| {
                    this.ask_remove_builtin(&n, &edited);
                })));
            }
            rows = rows.child(row);
        }
        col.child(boxed(rows))
    }

    /// Settings › Speech (wheel-7w13): the speech-to-text model dictation and voice mode use, and
    /// every model with its size, source, folder and whether it is on this Mac, each with Download or
    /// Redownload and Remove. It reads the app's speech entity, so it shows with wheeld out of reach.
    fn speech_page(&self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::speech::Cmd;
        use crate::speech_models::{self, SPEECH_TO_TEXT};
        let root = speech_models::root();
        let m = &self.speech.manage;
        let (d, v) = (&self.speech.dictation, &self.speech.voice);
        let busy = m.downloading.is_some() || crate::speech_settings::other_download(d, v);
        let locked = crate::speech_settings::in_use(&m.chosen, &m.chosen, d, v);
        let chips: Vec<String> = SPEECH_TO_TEXT.iter().map(|x| x.name.trim_start_matches("Parakeet TDT 0.6b ").to_owned()).collect();
        let picker = segmented(&chips.iter().zip(SPEECH_TO_TEXT).map(|(t, x)| (t.as_str(), x == m.chosen)).collect::<Vec<_>>(), locked.is_some() || busy, cx, |_, index| {
            crate::speech::send(Cmd::ModelChoose(SPEECH_TO_TEXT[index].folder));
        });
        let mut pick = div().flex().flex_col()
            .child(div().flex().items_center().gap_2().px_3().py_2().child(div().flex_1().child(m.chosen.name)).child(picker))
            .child(divider())
            .child(div().px_3().py_2().text_xs().text_color(rgb(DIM)).child("v3 is multilingual. v2 hears English only and gets fewer developer terms right: 87% against v3’s 92% in Wheel’s benchmark (docs/voice-mode/stt-engines.md)."));
        if let Some(why) = locked {
            pick = pick.child(div().px_3().pb_2().text_xs().text_color(rgb(DIM)).child(format!("The model cannot change now: {why}")));
        }
        if let Some(offered) = m.offered {
            let downloading = m.downloading.filter(|(x, _)| *x == offered);
            let mut row = div().flex().items_start().gap_2().px_3().py_2().bg(rgb(crate::racks::SURFACE_CARD))
                .child(div().flex_1().min_w_0().text_xs().child(match downloading {
                    Some((_, f)) => format!("Downloading {} ({}), {}%", offered.name, offered.size(), (f * 100.).floor() as u32),
                    None => crate::speech_settings::offer(&offered, &root),
                }));
            if downloading.is_none() {
                row = row.child(button_state("Download", busy, click(cx, move |_| {
                    crate::speech::send(Cmd::ModelDownload(offered.folder));
                })));
            }
            row = row.child(button("Cancel", click(cx, |_| crate::speech::send(Cmd::ModelCancel))));
            pick = pick.child(divider()).child(row);
        }
        let mut rows = div().flex().flex_col();
        for (index, model) in speech_models::ALL.into_iter().enumerate() {
            if index > 0 {
                rows = rows.child(divider());
            }
            let on_disk = model.on_disk(&root);
            let downloading = m.downloading.filter(|(x, _)| *x == model).map(|(_, f)| f);
            let in_use = crate::speech_settings::in_use(&model, &m.chosen, d, v);
            let role = if model == speech_models::SILERO_VAD { "Hears when you stop speaking, for dictation and voice mode" } else if model == speech_models::SMART_TURN { "Judges whether you finished your sentence, for voice mode" } else if model == m.chosen { "Speech to text, in use" } else { "Speech to text" };
            let status = match (downloading, on_disk) {
                (Some(f), _) => format!("Downloading, {}%", (f * 100.).floor() as u32),
                (None, true) => "On this Mac".to_owned(),
                (None, false) => "Not downloaded".to_owned(),
            };
            let left = div().flex_1().min_w_0().flex().flex_col()
                .child(div().flex().gap_2().child(div().font_weight(FontWeight::SEMIBOLD).child(model.name)).child(div().text_xs().text_color(rgb(DIM)).child(model.size())))
                .child(div().text_xs().text_color(rgb(DIM)).child(role))
                .child(div().text_xs().text_color(rgb(DIM)).overflow_hidden().whitespace_nowrap().child(format!("From {}", model.source)))
                .child(div().text_xs().text_color(rgb(DIM)).child(model::tilde(&model.dir(&root).to_string_lossy())))
                .child(div().text_xs().text_color(rgb(if on_disk { crate::racks::ACCENT } else { DIM })).child(status));
            let folder = model.folder;
            let mut actions = div().flex_none().flex().gap_1();
            if downloading.is_some() {
                actions = actions.child(button("Cancel", click(cx, |_| crate::speech::send(Cmd::ModelCancel))));
            } else {
                actions = actions.child(button_state(if on_disk { "Redownload" } else { "Download" }, busy || in_use.is_some(), click(cx, move |_| {
                    crate::speech::send(Cmd::ModelDownload(folder));
                })));
                if on_disk {
                    actions = actions.child(button_state("Remove", in_use.is_some(), click(cx, move |_| {
                        crate::speech::send(Cmd::ModelRemove(folder));
                    })));
                }
            }
            rows = rows.child(div().flex().items_center().gap_2().px_3().py_2().child(left).child(actions));
        }
        let voicing = v.phase != crate::voice::Phase::Off;
        let picked = match m.picked_voice() {
            Some(v) => format!("{} ({})", v.name, v.detail(&m.language)),
            None => "System default".to_owned(),
        };
        let menu = div().id("speech-voice").flex().flex_none().items_center().justify_between().gap_2().w(px(240.)).px_2().py(px(2.)).rounded_sm().bg(rgb(SELECTED)).cursor_pointer()
            .child(div().text_sm().overflow_hidden().whitespace_nowrap().child(picked))
            .children(self.symbol("chevron.up.chevron.down", 11., DIM))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.ensure_settings_menu(cx);
                this.open_voice_menu();
                cx.notify();
            }));
        let why = if voicing { "Voice mode is on" } else { "Hear the voice" };
        let speaker = div().id("speech-hear-voice").flex().flex_none().items_center().justify_center().w(px(22.)).h(px(22.)).rounded_sm().cursor_pointer().aria_label(why)
            .children(self.symbol("speaker.wave.2", 13., if voicing { DIM } else { TEXT }))
            .tooltip(crate::tooltip::tip(why))
            .on_mouse_down(MouseButton::Left, click(cx, move |_| {
                if !voicing {
                    crate::speech::send(Cmd::VoicePreview);
                }
            }));
        let hear = div().flex().flex_col()
            .child(div().flex().items_center().gap_2().px_3().py_2().child(div().flex_1().child("Voice")).child(menu).child(speaker))
            .child(divider())
            .child(div().px_3().py_2().text_xs().text_color(rgb(DIM)).child(crate::speech_settings::BETTER_VOICES));
        let narrator = self.narrator_box(cx);
        let mut col = div().flex().flex_col().gap_4()
            .child(titled("Voice", boxed(hear)))
            .child(titled("Narrator model", boxed(narrator)))
            .child(titled("Speech to text", boxed(pick)))
            .child(titled("Models", boxed(rows)));
        if let Some(problem) = &m.problem {
            col = col.child(div().text_xs().text_color(rgb(ORANGE)).child(format!("⚠ {problem}")));
        }
        col.child(div().text_xs().text_color(rgb(DIM)).child(format!("Dictation and voice mode run these on this Mac; your voice never leaves it. Each download is checked against its pinned SHA-256 before it is kept in {}.", model::tilde(&root.to_string_lossy()))))
    }

    /// The model that speaks for each agent in voice mode, kept by the connected wheeld.
    fn narrator_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows = div().flex().flex_col();
        for (agent, title) in NARRATORS {
            let setting = self.settings.setting(&voice_model_key(agent)).filter(|_| self.link == Link::Up);
            let text = match setting {
                Some(s) => model_title(s, &s.value),
                None if self.link != Link::Up => "Not connected".to_owned(),
                None => "Needs a newer wheeld".to_owned(),
            };
            let mut menu = div().id(gpui::SharedString::from(format!("narrator-{agent}"))).flex().flex_none().items_center().justify_between().gap_2().w(px(240.)).px_2().py(px(2.)).rounded_sm().bg(rgb(if setting.is_some() { SELECTED } else { BOX }))
                .child(div().text_sm().overflow_hidden().whitespace_nowrap().text_color(rgb(if setting.is_some() { TEXT } else { DIM })).child(text))
                .children(self.symbol("chevron.up.chevron.down", 11., DIM));
            if setting.is_some() {
                menu = menu.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.ensure_settings_menu(cx);
                    this.open_narrator_menu(agent);
                    cx.notify();
                }));
            }
            rows = rows.child(div().flex().items_center().gap_2().px_3().py_2().child(div().flex_1().child(title)).child(menu));
            if let Some(refusal) = self.settings.refusals.get(&narrator_field(&voice_model_key(agent))) {
                rows = rows.child(div().px_3().pb_2().text_xs().text_color(rgb(RED)).child(format!("✗ {refusal}")));
            }
            rows = rows.child(divider());
        }
        rows.child(div().px_3().py_2().text_xs().text_color(rgb(DIM)).child("Speaks for the agent in voice mode. Uses that account’s usage."))
    }

    pub(super) fn open_narrator_menu(&mut self, agent: &str) {
        let key = voice_model_key(agent);
        let Some(s) = self.settings.setting(&key) else { return };
        let items = s.choices.iter().map(|v| (v.clone(), model_title(s, v), *v == s.value)).collect();
        self.open_settings_menu(MenuFor::Narrator(key), items);
    }

    /// Set the narrator model; its default is kept by setting nothing.
    pub(super) fn choose_narrator(&mut self, key: &str, value: String) {
        let field = narrator_field(key);
        let unset = self.settings.setting(key).is_some_and(|s| s.default == value);
        let (key, space) = (field.key.clone(), self.settings.project.clone());
        self.change_setting(&field, |req| match unset {
            true => ClientMsg::SettingUnset { req: Some(req), key, space, machine: true },
            false => ClientMsg::SettingSet { req: Some(req), key, value, space, machine: true },
        });
    }

    /// The voice row's pop-up menu: every listed voice with its quality, the spoken one checked.
    pub(super) fn open_voice_menu(&mut self) {
        let m = &self.speech.manage;
        let language = &m.language;
        let picked = m.picked_voice().map(|v| v.id.as_str());
        let items = m.voices.iter().map(|v| (v.id.clone(), format!("{} ({})", v.name, v.detail(language)), picked == Some(v.id.as_str()))).collect();
        self.open_settings_menu(MenuFor::Voice, items);
    }

    /// Open a settings pop-up menu of `(value, title, checked)`; the value picked reaches
    /// `settings_menu_chosen`.
    fn open_settings_menu(&mut self, menu: MenuFor, items: Vec<(String, String, bool)>) {
        let Some(dialogs) = self.settings_menu.dialogs.as_mut() else { return };
        let ids: Vec<String> = (0..items.len()).map(|i| i.to_string()).collect();
        let entries: Vec<_> = items.iter().zip(&ids).map(|((_, title, on), id)| crate::appkit::MenuItem { id, title, enabled: true, on: *on, submenu: vec![] }).collect();
        self.settings_menu.built = dialogs.context_menu(&entries);
        self.settings_menu.values = items.into_iter().map(|(value, _, _)| value).collect();
        self.settings_menu.menu = menu;
    }

    pub fn settings_menu_chosen(&mut self, item: &str) {
        let values = std::mem::take(&mut self.settings_menu.values);
        if let Some(value) = item.parse::<usize>().ok().and_then(|i| values.into_iter().nth(i)) {
            match std::mem::take(&mut self.settings_menu.menu) {
                MenuFor::Voice => crate::speech::send(crate::speech::Cmd::VoiceChoose(value)),
                MenuFor::Narrator(key) => self.choose_narrator(&key, value),
            }
        }
    }

    /// Make the menu's AppKit side once, answering into this window.
    pub(super) fn ensure_settings_menu(&mut self, cx: &mut Context<Self>) {
        if self.settings_menu.dialogs.is_some() {
            return;
        }
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        self.settings_menu.dialogs = Some(crate::appkit::Dialogs::new(self.hidden, tx));
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(answer) = rx.next().await {
                if let crate::appkit::Answer::Menu(item) = answer && this.update(cx, |c, cx| { c.settings_menu_chosen(&item); cx.notify(); }).is_err() {
                    break;
                }
            }
        }).detach();
    }

    /// The files an update would change that a person edited, each with its diff, and the choice.
    fn edited_sheet(&self, name: &str, files: &[wheel_proto::EditedFile], cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().flex().flex_col().gap_2();
        for file in files {
            list = list.child(div().font_weight(FontWeight::SEMIBOLD).child(file.path.clone()))
                .child(div().p_2().rounded_sm().bg(rgb(crate::racks::BG_PANE)).font_family("Menlo").text_xs().child(file.diff.clone()));
        }
        let (n1, n2) = (name.to_owned(), name.to_owned());
        div().flex().flex_col().gap_2().p_3().border_t_1().border_color(rgb(LINE)).max_h(px(300.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("You edited {} in “{name}”", if files.len() == 1 { "a file".to_owned() } else { format!("{} files", files.len()) })))
            .child(div().text_xs().text_color(rgb(DIM)).child(format!("The update changes {} as shown. Keep your edits, or replace them with the new version.", if files.len() == 1 { "it" } else { "them" })))
            .child(div().id("edited-files").overflow_y_scroll().flex_1().min_h_0().child(list))
            .child(div().flex().justify_end().gap_2()
                .child(button("Cancel", click(cx, |this| { this.settings.builtins.edited = None; })))
                .child(button("Keep My Edits", click(cx, move |this| { this.update_builtin(&n1, OnEdited::Keep); })))
                .child(button("Replace", click(cx, move |this| { this.update_builtin(&n2, OnEdited::Replace); }))))
    }

    /// Settings › Guidance in two columns: the documents on the left, what one agent is given on
    /// the right.
    fn guidance_page(&self, cx: &mut Context<Self>) -> gpui::Div {
        if self.link != Link::Up {
            return notice("Not connected to wheeld.", Some("Guidance lives in files the server reads; it shows here once the server answers."));
        }
        let g = &self.settings.guidance;
        let mut col = div().flex().flex_col().gap_3()
            .child(div().text_xs().text_color(rgb(DIM)).child("Guidance is text Wheel gives every agent when its pane starts. Wheel carries it as you wrote it and enforces nothing. An agent keeps the guidance it started with; a pane started or restarted after an edit reads the new text."));
        if let Some(error) = &g.error {
            col = col.child(div().text_xs().text_color(rgb(ORANGE)).child(format!("⚠ {error}")));
        }
        if !g.loaded() {
            if g.error.is_none() {
                col = col.child(div().text_color(rgb(DIM)).child("Asking wheeld for its guidance…"));
            }
            return col;
        }
        let tint = |id: &str| match id {
            "wheel" => crate::racks::TEXT_SECONDARY,
            "all" => crate::racks::ACCENT,
            _ => GREEN,
        };
        let summary = |file: &wheel_proto::GuidanceFile| {
            let lines = file.text.split('\n').count();
            if file.text.trim().is_empty() { "Empty. Adds nothing.".to_owned() } else { format!("{lines} {}", if lines == 1 { "line" } else { "lines" }) }
        };
        let mut docs = div().flex().flex_col().gap_1().w(px(250.)).flex_none().child(div().font_weight(FontWeight::SEMIBOLD).child("Documents"));
        let row = |id: String, title: String, meta: String, path: Option<String>, agent: Option<String>, editable: bool, cx: &mut Context<Self>| {
            let selected = g.focus.as_deref() == Some(id.as_str()) || (agent.is_some() && agent.as_deref() == Some(g.preview_agent.as_str()) && g.focus.is_none());
            let mut r = div().flex().flex_col().gap(px(2.)).p_2().rounded_sm().cursor_pointer().border_1().border_color(rgb(if selected { tint(&id) } else { LINE }))
                .child(div().flex().items_center().gap_1().child(div().text_color(rgb(tint(&id))).child("●")).child(div().flex_1().font_weight(FontWeight::MEDIUM).child(title)))
                .child(div().text_xs().text_color(rgb(DIM)).child(meta));
            if let Some(path) = &path {
                r = r.child(div().text_xs().text_color(rgb(DIM)).overflow_hidden().whitespace_nowrap().child(model::tilde(path)));
            }
            if editable {
                let a = agent.clone();
                r = r.child(div().flex().justify_end().child(button("Open in Editor", click(cx, move |this| {
                    this.open_guidance_file(a.as_deref());
                }))));
            }
            let (id_c, agent_c) = (id.clone(), agent.clone());
            r.on_mouse_down(MouseButton::Left, click(cx, move |this| {
                if let Some(agent) = &agent_c {
                    this.preview_guidance(agent);
                }
                this.settings.guidance.focus = Some(id_c.clone());
            }))
        };
        docs = docs.child(row("wheel".into(), "Wheel’s guidance".into(), "Ships with Wheel. Read-only.".into(), None, None, false, cx));
        if let Some(all) = g.files.iter().find(|f| f.agent.is_none()) {
            docs = docs.child(row("all".into(), "Your guidance for all agents".into(), summary(all), Some(all.path.clone()), None, true, cx));
        }
        docs = docs.child(div().text_xs().text_color(rgb(DIM)).pt_1().child("Per agent"));
        for file in g.files.iter().filter(|f| f.agent.is_some()) {
            let name = file.agent.clone().unwrap_or_default();
            docs = docs.child(row(name.clone(), name.clone(), summary(file), Some(file.path.clone()), Some(name.clone()), true, cx));
        }
        let mut preview = div().flex_1().flex().flex_col().gap_2()
            .child(div().flex().items_center().gap_1().font_weight(FontWeight::SEMIBOLD).child("What").child(div().px_2().rounded_md().bg(rgba((crate::racks::DONE << 8) | 0x2E)).child(g.preview_agent.clone())).child("is given"))
            .child(div().text_xs().text_color(rgb(DIM)).child("Read-only: Wheel’s guidance, then yours for every agent, then yours for this agent. Press an agent on the left to see its text. The pane’s artifacts and seat line are added when the pane starts."));
        for segment in g.segments() {
            let empty = segment.text.is_empty();
            preview = preview.child(div().flex().flex_col().gap_1().p_2().rounded_sm().border_1().border_color(rgb(if g.focus.as_deref() == Some(segment.id.as_str()) { tint(&segment.id) } else { LINE }))
                .child(div().flex().items_center().gap_1().text_xs().text_color(rgb(DIM)).child(div().text_color(rgb(tint(&segment.id))).child("●")).child(segment.title.clone()))
                .child(if empty { div().text_xs().text_color(rgb(DIM)).child("Empty. This file adds nothing.") } else { div().font_family("Menlo").text_xs().child(segment.text.clone()) }));
        }
        col.child(div().flex().items_start().gap_4().child(docs).child(preview))
    }

    /// The Project tab: every project down the side, a topic picker, and the project's rows.
    fn project_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        if self.link == Link::Up && self.spaces.is_empty() {
            return notice("No projects yet.", Some("A project’s settings live in the wheel.toml at its folder’s root. Open a folder as a space to set them here."));
        }
        let mut list = div().flex().flex_col().gap_1().w(px(190.)).flex_none().child(div().text_xs().text_color(rgb(DIM)).child("Projects"));
        for space in self.spaces.iter() {
            let selected = self.settings.project.as_ref() == Some(&space.id);
            let id = space.id.clone();
            list = list.child(div().flex().flex_col().p_2().rounded_sm().cursor_pointer().bg(rgb(if selected { SELECTED } else { BOX }))
                .child(space.name.clone())
                .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                    this.select_settings_project(&id);
                })));
        }
        let topics: Vec<Topic> = Topic::ALL.into_iter().filter(|t| *t != Topic::Chat && *t != Topic::Terminal && !self.settings.settings_in(Layer::Project, *t).is_empty()).collect();
        let picked = self.settings.project_topic;
        let labels: Vec<(String, bool)> = topics.iter().map(|t| (t.title().to_owned(), *t == picked)).collect();
        let picker = segmented(&labels.iter().map(|(l, a)| (l.as_str(), *a)).collect::<Vec<_>>(), false, cx, move |this, index| {
            if let Some(t) = topics.get(index) {
                this.settings.project_topic = *t;
            }
        });
        let form = self.settings_form(Layer::Project, picked, cx);
        let content = self.content(Layer::Project, form, cx);
        div().flex().items_start().gap_4().child(list).child(div().flex_1().flex().flex_col().gap_3().child(picker).child(content))
    }

    /// Settings › Devices: the addresses another device can dial, the port, and a QR code holding
    /// the URL, token and certificate fingerprint a phone needs to pair; then the paired devices.
    /// Every server this app knows, with its state and the three things to do to it.
    fn connections_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let groups = crate::directory::groups();
        let listed = crate::servers::load(&crate::servers::default_file());
        let mut rows = div().flex().flex_col().child(self.connection_row("local", "This Mac", "laptopcomputer", "This Mac's own wheeld", groups.iter().find(|g| g.key == "local").map(|g| (g.up, g.restart.blocks(), g.unpaired)), true, cx));
        for host in listed {
            let group = groups.iter().find(|g| g.key == host.id);
            let icon = group.map(|g| g.icon()).unwrap_or("server.rack");
            let address = host.answered.clone().or_else(|| host.addresses.first().map(|a| a.url.clone())).unwrap_or_default();
            let state = host.enabled.then(|| group.map(|g| (g.up, g.restart.blocks(), g.unpaired)).unwrap_or((false, false, false)));
            rows = rows.child(self.connection_row(&host.id, &host.label, icon, &address, state, host.enabled, cx));
        }
        div().flex().flex_col().gap_3()
            .child(rows)
            .child(self.found_hosts(cx))
            .child(self.add_host_field(cx))
    }

    /// One server: its mark, name and address, its state in words, and icon buttons to reconnect,
    /// turn it off or on, and remove it. This Mac's own wheeld has none of the three.
    fn connection_row(&mut self, key: &str, name: &str, icon: &'static str, address: &str, state: Option<(bool, bool, bool)>, enabled: bool, cx: &mut Context<Self>) -> gpui::Div {
        let (words, color) = match state {
            None => ("Off", DIM),
            Some((true, ..)) => ("Connected", GREEN),
            Some((false, true, _)) => ("Restarting", ORANGE),
            Some((false, false, true)) => ("Pair again", RED),
            Some((false, false, false)) => ("Not connected", RED),
        };
        let local = key == "local";
        let icon_button = |this: &Self, id: String, symbol: &'static str, tip: &'static str, on: Box<dyn Fn(&mut Client)>, cx: &mut Context<Self>| {
            div().id(gpui::SharedString::from(id)).size(px(24.)).flex_none().flex().items_center().justify_center().rounded_md().cursor_pointer()
                .hover(|d| d.bg(rgb(BOX))).tooltip(crate::tooltip::tip(tip))
                .children(this.symbol(symbol, 13., TEXT))
                .on_mouse_down(MouseButton::Left, click(cx, move |c| on(c)))
        };
        let mut actions = div().flex().items_center().gap_1().w(px(84.)).flex_none();
        if !local {
            let (k1, k2, k3) = (key.to_owned(), key.to_owned(), key.to_owned());
            if enabled {
                actions = actions.child(icon_button(self, format!("reconnect-{key}"), "arrow.clockwise", "Reconnect", Box::new(move |_| crate::directory::ask(crate::directory::Ask::Reconnect { server: k1.clone() })), cx));
            } else {
                actions = actions.child(div().size(px(24.)).flex_none());
            }
            let (symbol, tip) = if enabled { ("pause.circle", "Turn off") } else { ("play.circle", "Turn on") };
            actions = actions.child(icon_button(self, format!("enable-{key}"), symbol, tip, Box::new(move |_| crate::directory::ask(crate::directory::Ask::SetEnabled { server: k2.clone(), enabled: !enabled })), cx));
            actions = actions.child(icon_button(self, format!("remove-{key}"), "trash", "Remove", Box::new(move |_| crate::directory::ask(crate::directory::Ask::Remove { server: k3.clone() })), cx));
        }
        div().flex().items_center().gap_3().py_2().border_b_1().border_color(rgb(LINE))
            .child(div().w(px(20.)).flex_none().flex().justify_center().children(self.symbol(icon, 15., TEXT)))
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(name.to_owned()))
                .child(div().text_xs().text_color(rgb(DIM)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(address.to_owned())))
            .child(div().w(px(110.)).flex_none().text_xs().text_color(rgb(color)).child(words))
            .child(actions)
    }

    fn devices_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        if self.link != Link::Up {
            return notice("wheeld unreachable", Some("Devices come from the daemon; they show here once it answers."));
        }
        if self.settings.devices.info.is_none() {
            return notice("Asking wheeld how devices reach it…", None);
        }
        let tailnet = self.tailnet_block(cx);
        let pairing = self.pairing_block(cx);
        let paired = self.paired_block(cx);
        div().flex().flex_col().gap_4().child(tailnet).child(pairing).child(paired)
    }

    /// One line whose dot, name, text, button and Turn Off hold their places in every state.
    fn tailnet_block(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        use wheel_proto::TailnetState as State;
        let line = self.tailnet_line();
        let dot = match line.state {
            State::Off => DIM,
            State::Starting | State::NeedsLogin | State::NeedsApproval => ORANGE,
            State::Running => GREEN,
            State::Failed => RED,
        };
        // A long problem takes the line's second row, and hovering shows all of it.
        let mut text = div().id("tailnet-text").flex_1().min_w(px(0.)).overflow_hidden().text_ellipsis().tooltip(crate::tooltip::tip(&line.text)).child(line.text.clone());
        text = if line.address { text.whitespace_nowrap().font_family("Menlo").text_xs() } else { text.line_clamp(2) };
        if line.refused {
            text = text.text_color(rgb(RED));
        }
        let press = line.press.clone();
        let enabled = press != model::TailnetPress::Nothing;
        let button = slot_button(line.button, line.primary, enabled, cx.listener(move |this, _, _, cx| {
            match &press {
                model::TailnetPress::TurnOn => this.set_tailnet(true),
                model::TailnetPress::Open(url) => cx.open_url(url),
                model::TailnetPress::Copy(url) => cx.write_to_clipboard(ClipboardItem::new_string(url.clone())),
                model::TailnetPress::Nothing => {}
            }
            cx.stop_propagation();
            cx.notify();
        }));
        let mut off = div().w(px(56.)).flex_none().flex().justify_end().text_xs().text_color(rgb(DIM));
        if line.turn_off {
            off = off.cursor_pointer().child("Turn Off").on_mouse_down(MouseButton::Left, click(cx, |this| this.set_tailnet(false)));
        }
        boxed(div().h(px(46.)).px_3().flex().items_center().gap_2()
            .child(div().w(px(8.)).h(px(8.)).flex_none().rounded_full().bg(rgb(dot)))
            .child(div().w(px(56.)).flex_none().font_weight(FontWeight::SEMIBOLD).child("Tailnet"))
            .child(text).child(button).child(off)).flex_none()
    }

    /// The QR code and addresses another device pairs with, or why there are none.
    fn pairing_block(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let now = now_ms();
        let qr_rows = self.settings.devices.pairing_json(now).map(|payload| self.qr_rows(&payload));
        let d = &self.settings.devices;
        let Some(info) = &d.info else { return div() };
        if let Some(problem) = &info.problem {
            return notice("Remote access did not start", Some(problem));
        }
        if info.listen.is_none() {
            return div().flex().flex_col().gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Remote access is off"))
                .child(div().text_xs().text_color(rgb(DIM)).child("Add this to this machine’s wheel.toml, or set remote.listen on the General tab, then restart wheeld:"))
                .child(div().p_2().rounded_sm().bg(rgb(BOX)).border_1().border_color(rgb(LINE)).font_family("Menlo").child("[remote]\nlisten = \"0.0.0.0:7430\""));
        }
        let mut addresses = div().flex().gap_1().flex_wrap();
        for address in &info.addresses {
            let active = d.address() == Some(address.as_str());
            let a = address.clone();
            addresses = addresses.child(div().px_2().py(px(2.)).rounded_sm().cursor_pointer().text_xs().bg(rgb(if active { SELECTED } else { BOX })).child(address.clone())
                .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                    this.settings.devices.picked = Some(a.clone());
                })));
        }
        let row = |label: &str, value: String| div().flex().gap_2().text_xs().child(div().w(px(84.)).text_color(rgb(DIM)).child(label.to_owned())).child(div().font_family("Menlo").child(value));
        let mut left = div().flex_1().flex().flex_col().gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Pair a device"))
            .child(div().text_xs().text_color(rgb(DIM)).child("Address in the code"))
            .child(addresses)
            .child(row("Port", info.port.to_string()))
            .child(row("Listening on", info.listen.clone().unwrap_or_default()))
            .child(row("Fingerprint", info.fingerprint.clone()));
        let mut make = div().flex().items_center().gap_2().child(button(if d.live_token(now).is_none() { "Make a pairing code" } else { "Make another code" }, click(cx, |this| {
            this.request_pairing_code();
        })));
        let live_code_expires = d.code.as_ref().map(|(_, expires)| *expires).filter(|expires| *expires > now);
        if let Some(expires) = live_code_expires {
            let secs = (expires - now) / 1000;
            make = make.child(div().text_xs().text_color(rgb(DIM)).child(format!("Works once, for {}:{:02} more.", secs / 60, secs % 60)));
        }
        make = make.child(button("Pair a device…", click(cx, |this| this.show_pairing_window())));
        left = left.child(make);
        let qr: gpui::Div = match qr_rows {
            Some(rows) if rows.is_empty() => div().w(px(220.)).text_xs().text_color(rgb(ORANGE)).child("The pane host could not draw the code."),
            Some(rows) => {
                let n = rows.len().max(1);
                let cell = (220. / n as f32).floor().max(1.);
                let mut grid = div().flex().flex_col().p_2().bg(rgb(crate::racks::QR_LIGHT)).rounded_sm();
                for r in rows {
                    let mut line = div().flex();
                    for ch in r.chars() {
                        line = line.child(div().w(px(cell)).h(px(cell)).bg(rgb(if ch == '1' { crate::racks::QR_DARK } else { crate::racks::QR_LIGHT })));
                    }
                    grid = grid.child(line);
                }
                grid
            }
            None => div().w(px(220.)).text_xs().text_color(rgb(DIM)).child(format!("No pairing code: {}", d.unavailable())),
        };
        if live_code_expires.is_some() {
            self.redraw_in(1000, cx);
        }
        div().flex().items_start().gap_4().child(left).child(qr)
    }

    fn paired_block(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let now = now_ms();
        let can_allow = self.server_has("device_allow");
        let d = &self.settings.devices;
        let mut paired = div().flex().flex_col().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).child("Paired devices"));
        if d.paired.is_empty() {
            paired = paired.child(div().text_xs().text_color(rgb(DIM)).child("None yet. Scan the code from the iPhone app."));
        }
        for device in &d.paired {
            let id = device.id.clone();
            let refused = device.refused;
            let seen = if refused { "Revoked".to_owned() } else if device.connected > 0 { "Connected".to_owned() } else { format!("Last seen {}", ago(now.saturating_sub(device.last_seen_ms))) };
            paired = paired.child(div().flex().items_center().gap_2().py_1().border_b_1().border_color(rgb(LINE))
                .child(div().flex().flex_col().child(device.name.clone()).child(div().text_xs().text_color(rgb(DIM)).child(seen)))
                .child(div().flex_1())
                .child(slot_button(if refused { "Allow" } else { "Revoke" }, false, !refused || can_allow, click(cx, move |this| {
                    if !refused {
                        this.revoke_device(&id);
                    } else if can_allow {
                        this.allow_device(&id);
                    }
                }))));
        }
        paired
    }
}

fn ago(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 60 {
        "just now".into()
    } else if secs < 3600 {
        format!("{} min ago", secs / 60)
    } else if secs < 86_400 {
        format!("{} h ago", secs / 3600)
    } else {
        format!("{} days ago", secs / 86_400)
    }
}

/// The `wheel` beside this program (`Contents/Helpers/wheel` in the app, or a sibling), when the
/// build carries one.
fn bundled_wheel() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [dir.join("../Helpers/wheel"), dir.join("wheel")].into_iter().find(|p| p.is_file())
}

fn notice(title: &str, detail: Option<&str>) -> gpui::Div {
    let mut col = div().flex().flex_col().items_center().gap_1().py_12().child(title.to_owned());
    if let Some(detail) = detail {
        col = col.child(div().text_xs().text_color(rgb(DIM)).child(detail.to_owned()));
    }
    col
}

pub(super) fn titled(title: &str, body: gpui::Div) -> gpui::Div {
    div().flex().flex_col().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).child(title.to_owned())).child(body)
}

pub(super) fn boxed(rows: gpui::Div) -> gpui::Div {
    div().rounded_md().bg(rgb(BOX)).border_1().border_color(rgb(LINE)).overflow_hidden().child(rows)
}

pub(super) fn divider() -> gpui::Div {
    div().h(px(1.)).bg(rgb(LINE))
}

pub(super) fn checkbox(on: bool) -> gpui::Div {
    div().w(px(14.)).h(px(14.)).rounded_sm().border_1().border_color(rgb(crate::racks::TEXT_TERTIARY)).bg(rgb(if on { crate::racks::ACCENT } else { PANEL })).flex().items_center().justify_center().text_xs().text_color(rgb(crate::racks::BG_PANE)).child(if on { "✓" } else { "" })
}

fn preference_switch(label: &'static str, detail: &'static str, on: bool, press: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> gpui::Div {
    div().flex().items_center().justify_between().gap_4().px_3().py_3().cursor_pointer()
        // The text takes what the switch leaves and wraps; a long detail otherwise pushes the switch off the row.
        .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap_1().child(label)
            .child(div().text_xs().text_color(rgb(DIM)).child(detail)))
        .child(switch(on).flex_none())
        .on_mouse_down(MouseButton::Left, press)
}

fn switch(on: bool) -> gpui::Div {
    div().w(px(30.)).h(px(16.)).rounded_full().bg(rgb(if on { crate::racks::ACCENT } else { crate::racks::LINE_DIVIDER })).flex().items_center().child(div().w(px(12.)).h(px(12.)).rounded_full().bg(rgb(crate::racks::TEXT_PRIMARY)).ml(px(if on { 16. } else { 2. })))
}

/// A press handler that runs `act`, stops the press reaching what lies beneath and redraws.
pub(super) fn click(cx: &mut Context<Client>, act: impl Fn(&mut Client) + 'static) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _, _, cx| {
        act(this);
        cx.stop_propagation();
        cx.notify();
    })
}

/// A press handler that rewrites an ordered setting's list of chosen words with `edit`.
fn write_order(cx: &mut Context<Client>, field: &Field, on: &[String], edit: impl Fn(&mut Vec<String>) + 'static) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let (field, on) = (field.clone(), on.to_vec());
    click(cx, move |this| {
        let mut words = on.clone();
        edit(&mut words);
        this.write_control(&field, words.join(","));
    })
}

/// A button of one width, so its label never moves it or its neighbours.
fn slot_button(label: &str, primary: bool, enabled: bool, on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> gpui::Div {
    let mut b = div().w(px(128.)).flex_none().flex().justify_center().py(px(3.)).rounded_sm().text_xs()
        .bg(rgb(if !enabled { BOX } else if primary { crate::racks::ACCENT } else { SELECTED }))
        .text_color(rgb(if !enabled { DIM } else if primary { crate::racks::TEXT_PRIMARY } else { TEXT }))
        .border_1().border_color(rgb(LINE)).child(label.to_owned());
    if enabled {
        b = b.cursor_pointer().on_mouse_down(MouseButton::Left, on);
    }
    b
}

pub(super) fn button(label: &str, on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> gpui::Div {
    button_state(label, false, on)
}

fn button_state(label: &str, disabled: bool, on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> gpui::Div {
    div().px_2().py(px(2.)).rounded_sm().text_xs().bg(rgb(if disabled { BOX } else { SELECTED })).text_color(rgb(if disabled { DIM } else { TEXT })).cursor_pointer().child(label.to_owned()).on_mouse_down(MouseButton::Left, on)
}

/// A one-line field: its text, or its placeholder greyed and italic when it is empty; its input
/// (`fields`) while it is edited, a red border when refused.
fn text_field(text: &str, placeholder: &str, editing: Option<gpui::AnyElement>, refused: bool, saving: bool, on: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> gpui::Div {
    let empty = text.is_empty();
    let mut f = div().flex_1().min_w(px(0.)).px_2().py(px(3.)).rounded_sm().bg(rgb(crate::racks::BG_PANE)).border_1().border_color(rgb(if refused { RED } else if editing.is_some() { crate::racks::ACCENT } else { LINE }))
        .overflow_hidden().whitespace_nowrap().flex().items_center().cursor_text().on_mouse_down(MouseButton::Left, on);
    if saving {
        f = f.text_color(rgb(DIM));
    }
    match editing {
        Some(input) => f.child(div().flex_1().min_w(px(0.)).child(input)),
        None if empty => f.child(div().text_color(rgb(crate::racks::TEXT_TERTIARY)).italic().child(placeholder.to_owned())),
        None => f.child(text.to_owned()),
    }
}

/// The preset area a settings topic's page saves.
fn preset_area(topic: Topic) -> Option<PresetArea> {
    match topic {
        Topic::Chat => Some(PresetArea::Chat),
        Topic::Terminal => Some(PresetArea::Terminal),
        Topic::Interface => Some(PresetArea::Interface),
        _ => None,
    }
}

/// A row of chips, one lit; `pick` gets the index pressed.
fn segmented(items: &[(&str, bool)], disabled: bool, cx: &mut Context<Client>, pick: impl Fn(&mut Client, usize) + 'static + Clone) -> gpui::Div {
    let mut row = div().flex().gap_1().flex_none();
    for (index, (label, active)) in items.iter().enumerate() {
        let pick = pick.clone();
        row = row.child(div().px_2().py(px(2.)).rounded_sm().text_xs().cursor_pointer().bg(rgb(if *active { SELECTED } else { BOX })).text_color(rgb(if disabled { DIM } else { TEXT })).child(label.to_string())
            .on_mouse_down(MouseButton::Left, click(cx, move |this| {
                if !disabled {
                    pick(this, index);
                }
            })));
    }
    row
}

impl Client {
    /// The settings card's title: "Settings", and the server they belong to in its colour while
    /// the app knows more than one.
    pub fn settings_title(&self) -> (String, Option<String>) {
        let groups = crate::directory::groups();
        match groups.iter().find(|g| g.key == self.server()).filter(|_| groups.len() > 1) {
            Some(g) => (format!("Settings · {}", g.name), g.color.clone()),
            None => ("Settings".to_owned(), None),
        }
    }

}

/// The settings card's pop-up menu: its AppKit side, the open menu's values by item, and what
/// it listed (the debug state's).
#[derive(Default)]
enum MenuFor {
    #[default]
    Voice,
    /// The narrator model menu, by its setting's key.
    Narrator(String),
}

const NARRATORS: [(&str, &str); 2] = [("claude", "Claude"), ("codex", "Codex")];

fn narrator_field(key: &str) -> Field {
    Field { layer: Layer::Global, key: key.to_owned(), project: None }
}

fn voice_model_key(agent: &str) -> String {
    format!("agent.{agent}.voice_model")
}

/// A model as the menu names it: the daemon's name for it (a bare word capitalised), with
/// "(default)" after the default.
fn model_title(setting: &wheel_proto::SettingInfo, value: &str) -> String {
    let name = setting.choices.iter().position(|c| c == value).and_then(|i| setting.choice_names.get(i)).map_or(value, String::as_str);
    let mut name = name.to_owned();
    if !name.contains(|c: char| c.is_ascii_digit()) && let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    if value == setting.default { format!("{name} (default)") } else { name }
}

#[derive(Default)]
pub struct SettingsMenu {
    menu: MenuFor,
    dialogs: Option<crate::appkit::Dialogs>,
    values: Vec<String>,
    pub built: Vec<serde_json::Value>,
}

/// A view dragged in Settings › Interface › Views, and the chip that follows the pointer.
#[derive(Clone)]
struct PinDrag {
    mode: String,
    title: String,
}

impl Render for PinDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().py_1().rounded_md().bg(rgb(SELECTED)).text_sm().text_color(rgb(TEXT)).child(self.title.clone())
    }
}
