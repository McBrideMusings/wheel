//! The notices over the window (Toasts.swift), the pairing window (PairingWindow.swift) and the
//! card that stands in for a quarantined pane (QuarantineCard.swift), as the client draws them;
//! the models are `crate::toasts`, `crate::pairing` and `crate::crash_guard`.
use super::*;
use super::settings::{BOX, DIM, LINE, PANEL, TEXT, button, checkbox, click, now_ms};
use crate::{pairing::{self, Pairing}, toast_motion::{Frame, Item}, toasts::{Act, Dismiss, LIMIT, Level, Toast, hidden, stack}};

type Widths = Rc<RefCell<HashMap<String, f32>>>;

/// A command button pressed and not yet answered.
pub(super) struct ToastRun {
    toast: String,
    label: String,
    command: String,
    /// The notice was posted again while the command ran.
    pub replaced: bool,
}

impl Client {
    // MARK: Notices

    /// Every notice now, in the order they stack from the top.
    pub fn toasts(&self) -> Vec<Toast> {
        // A pane drawn alone is pictured and fed as the pane only.
        if self.solo.is_some() {
            return vec![];
        }
        stack(&self.toast_sources, &self.posted, |pane| self.spaces.iter().any(|s| s.shown().any(|l| l.id == pane)))
    }
    /// Show `toast`, replacing one with the same id.
    pub fn post(&mut self, toast: Toast) {
        self.log(format!("toast {} posted: {}, {} actions", toast.id, toast.level.name(), toast.actions.len()));
        crate::toasts::post(&mut self.posted, toast);
    }
    /// A line for a check to read; the last 200 are kept, as the Mac app's and the pane host's logs are.
    pub fn log(&mut self, line: String) {
        wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, &line);
        self.log_local(line);
    }
    /// A line for a check to read that never leaves this app: one that quotes a name the person typed or an address.
    pub fn log_local(&mut self, line: String) {
        self.toast_log.push(line);
        if self.toast_log.len() > 200 {
            self.toast_log.drain(..self.toast_log.len() - 200);
        }
    }
    pub fn remove_toast(&mut self, id: &str) {
        self.posted.retain(|t| t.id != id);
    }
    /// The close button: whatever the toast does on close, then it is gone.
    pub fn dismiss_toast(&mut self, toast: &Toast) {
        self.log(format!("toast {} dismissed", toast.id));
        match &toast.dismiss {
            Dismiss::Posted => {}
            Dismiss::Restart(server) => crate::directory::ask(crate::directory::Ask::ForgetRestart { server: server.clone() }),
            Dismiss::ClientUpdate(stamp) => self.toast_sources.client_update_dismissed = Some(*stamp),
            Dismiss::ServerUpdate(key) => {
                self.toast_sources.server_update_dismissed = Some(key.clone());
                self.log(format!("server banner dismissed for {key}"));
            }
            Dismiss::RolledBack => super::server::forget_rolled_back(),
            Dismiss::AgentNotice(agent) => self.send(&ClientMsg::AgentNoticeDismiss { req: None, agent: agent.clone() }),
            Dismiss::LayoutError => self.toast_sources.layout_error = None,
        }
        self.remove_toast(&toast.id);
    }
    pub fn run_toast_action(&mut self, act: &Act, cx: &mut Context<Self>) {
        match act {
            Act::Relaunch => self.relaunch_client(),
            Act::RestartServer => self.restart_server(),
            Act::RetryRestart(server) if server == crate::daemon::LOCAL => super::server::restart(self.spaces.len()),
            Act::RetryRestart(server) => crate::directory::ask(crate::directory::Ask::Retry { window: self.window_id().to_owned(), server: server.clone() }),
            Act::CancelRollback => super::server::cancel_rollback(),
            Act::Run { toast, label, command, dir, pane } => self.run_toast_command(toast, label, command, dir.clone(), pane.clone()),
            Act::FocusPane(pane) => self.show_pane(pane),
            Act::ClosePane(pane) => self.ask_close_pane(pane),
            Act::TakeHostCopy(local) => self.take_host_copy(local, cx),
            Act::KeepMacCopy(local) => self.keep_mac_copy(local, cx),
        }
    }
    /// Have wheeld run a command button; a press while that command still runs does nothing.
    fn run_toast_command(&mut self, toast: &str, label: &str, command: &str, dir: Option<String>, pane: Option<String>) {
        if self.toast_runs.values().any(|run| run.toast == toast && run.command == command) {
            return;
        }
        let req = self.req();
        self.toast_runs.insert(req, ToastRun { toast: toast.to_owned(), label: label.to_owned(), command: command.to_owned(), replaced: false });
        self.log(format!("toast {toast}: {label} pressed"));
        self.send(&ClientMsg::ToastRun { req: Some(req), label: label.to_owned(), command: command.to_owned(), dir, pane });
    }
    /// A command button's command ended: success takes its toast down, a failure says why beside it.
    fn toast_run_ended(&mut self, req: u64, failed: Option<&String>) {
        let Some(run) = self.toast_runs.remove(&req) else { return };
        match failed {
            None => {
                // A toast posted again under the same id since the press stays.
                if !run.replaced {
                    self.remove_toast(&run.toast);
                    // Every other window and client holds the same toast and its button.
                    if let Some(id) = run.toast.strip_prefix("notify:") {
                        self.send(&ClientMsg::NotifyClear { req: None, id: id.to_owned() });
                    }
                }
            }
            Some(why) => self.post(Toast::posted(format!("run:{}:{}", run.toast, run.label), Level::Error, format!("{} failed: {why}", run.label), None)),
        }
    }
    /// Show the space holding `pane` and give it the keyboard.
    pub fn show_pane(&mut self, pane: &str) {
        if let Some(space) = self.spaces.iter().find(|s| s.shown().any(|l| l.id == pane)).map(|s| s.id.clone()) {
            self.show_space_anywhere(&space);
        }
        self.jump_to(pane);
    }
    /// A layout op this window sends carries a request id, so wheeld's refusal of it becomes the
    /// layout-error notice; sending one clears the last.
    pub fn send_layout(&mut self, make: impl FnOnce(u64) -> ClientMsg) {
        self.send_layout_req(make);
    }
    /// `send_layout`, returning the request id so its answer can be told apart.
    pub fn send_layout_req(&mut self, make: impl FnOnce(u64) -> ClientMsg) -> u64 {
        self.toast_sources.layout_error = None;
        let req = self.req();
        self.layout_reqs.insert(req);
        let message = make(req);
        self.unzoom_for(&message);
        self.send(&message);
        req
    }
    /// A message the stack is built from. Returns whether it was one.
    pub fn on_toast_message(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::Toast { id, level, text, pane, buttons } => {
                let toast = format!("notify:{id}");
                self.toast_runs.values_mut().filter(|run| run.toast == toast).for_each(|run| run.replaced = true);
                self.post(Toast { buttons: buttons.clone(), ..Toast::posted(toast, Level::of(level), text.clone(), pane.clone()) });
            }
            ServerMsg::ToastClear { id } => self.remove_toast(&format!("notify:{id}")),
            ServerMsg::AgentNotice { agent, notice } => match notice {
                Some(notice) => {
                    let pane = self.spaces.iter().flat_map(|s| s.shown()).find(|l| l.agent.as_deref() == Some(agent)).map(|l| l.id.clone());
                    let mut toast = Toast::posted(format!("chat:{agent}"), Level::Warning, format!("{agent}: {notice}"), pane);
                    toast.dismiss = Dismiss::AgentNotice(agent.clone());
                    self.post(toast.about_pane());
                }
                None => self.remove_toast(&format!("chat:{agent}")),
            },
            ServerMsg::PermRequested { .. } | ServerMsg::PermResolved { .. } => {
                crate::perms::follow(&mut self.perms, message);
            }
            ServerMsg::DeviceConnected { name, address, paired, .. } => {
                self.pairing.device_connected(now_ms(), name, address, *paired);
                self.log_local(format!("device {name} connected from {address}, paired={paired}"));
            }
            ServerMsg::Error { req: Some(req), message, .. } if self.layout_reqs.remove(req) => {
                self.toast_sources.layout_error = Some(message.clone());
                super::sidebar::pane_layout_refused(*req);
                self.tray_answered(*req, true);
            }
            ServerMsg::Ok { req } if self.layout_reqs.remove(req) => self.tray_answered(*req, false),
            ServerMsg::Ok { req } if self.toast_runs.contains_key(req) => self.toast_run_ended(*req, None),
            ServerMsg::Error { req: Some(req), message, .. } if self.toast_runs.contains_key(req) => self.toast_run_ended(*req, Some(message)),
            _ => return false,
        }
        true
    }

    // MARK: The server

    /// Whether this window's wheeld is the one this app carries and controls; a paired remote
    /// wheeld is restarted and updated on its own machine, never from here.
    pub(super) fn on_local_server(&self) -> bool {
        self.endpoint.remote.is_none()
    }
    /// The source hash of the wheeld this app carries; None for a bare binary, another daemon,
    /// or a window on a remote wheeld.
    pub fn bundled_source(&self) -> Option<String> {
        if !self.on_local_server() {
            return None;
        }
        super::server::with(|s| s.control.service().and_then(|s| s.bundled_source.clone())).flatten()
    }
    /// The running wheeld's source hash, from its `status`; None before it answered one.
    pub fn running_source(&self) -> Option<&str> {
        self.settings.host.as_ref().map(|h| h.source.as_str())
    }
    /// A newer server is installed and waits for a restart (AppModel.serverRestartWaiting). The
    /// app never restarts it itself (ADR-0020); the notice, Settings and Restart Server follow this.
    pub fn restart_waiting(&self) -> bool {
        crate::server::restart_waiting(self.link == Link::Up, self.running_source(), self.bundled_source().as_deref(), self.server_offer.as_ref().map_or(0, |offer| offer.lacks().len()))
    }
    /// What a dismissed notice is about (AppModel.serverBannerKey).
    fn server_banner_key(&self) -> String {
        crate::server::banner_key(self.bundled_source().as_deref(), self.server_offer.as_ref().map(|offer| offer.protocol))
    }
    /// The header's word and dot colour for the server (AppModel.serverStatus).
    pub fn server_status_word(&self) -> crate::server::Status {
        let link = match self.link {
            Link::Connecting => crate::server::LinkKind::Connecting,
            Link::Up | Link::Incompatible { .. } => crate::server::LinkKind::Connected,
            Link::Down(_) => crate::server::LinkKind::Unreachable,
        };
        let remote = self.settings.devices.info.as_ref().map(|i| crate::server::Remote { problem: i.problem.is_some(), listening: i.listen.is_some() });
        let stopped = super::server::with(|s| s.stopped_by_menu).unwrap_or(false);
        if let Some(status) = self.on_local_server().then(super::server::restarting_status).flatten() {
            return status;
        }
        crate::server::status(link, self.restart_waiting() || matches!(self.link, Link::Incompatible { .. }), remote, stopped)
    }
    /// After each `status`: the notice follows whether a restart waits, and one line per connection
    /// says whether the running server is the bundled one (AppModel.logServerSource).
    pub fn note_server_source(&mut self) {
        let waiting = self.restart_waiting();
        self.toast_sources.server_updated = waiting.then(|| self.server_banner_key());
        let label = super::server::with(|s| s.control.service().map(|s| s.label.clone())).flatten();
        if let Some(label) = label {
            let line = crate::server::source_line(&label, self.running_source(), self.bundled_source().as_deref(), waiting);
            if self.server_source_logged.as_deref() != Some(&line) {
                self.server_source_logged = Some(line.clone());
                self.log(line);
            }
        }
    }
    /// Restart wheeld from what is installed, in one click; the app's one server control runs it.
    pub fn restart_server(&mut self) {
        match self.restart_via() {
            crate::server::RestartVia::Local => super::server::restart(self.spaces.len()),
            crate::server::RestartVia::Remote => crate::directory::ask(crate::directory::Ask::Update { window: self.window_id().to_owned(), server: self.server().to_owned() }),
            crate::server::RestartVia::Nothing => self.log("Restart Server: this window's server cannot be restarted from here".into()),
        }
    }
    /// What Restart Server does for the server this window shows.
    fn restart_via(&self) -> crate::server::RestartVia {
        let available = super::server::with(|s| s.control.available()).unwrap_or(false);
        let update = crate::directory::groups().into_iter().find(|g| g.key == self.server() && g.up).and_then(|g| g.update);
        crate::server::restart_via(self.on_local_server(), available, update)
    }
    /// Each render and each timer: the notices follow the app's server control (the restart
    /// window, the rollback countdown, what it rolled back to), and a timer redraws the countdown
    /// while it runs.
    pub fn tick_server(&mut self, cx: &mut Context<Self>) {
        let connected = self.link == Link::Up;
        let here = self.server().to_owned();
        let window = self.window_id().to_owned();
        let available = super::server::with(|s| s.control.available()).unwrap_or(false);
        self.toast_sources.restarts = crate::directory::groups().into_iter()
            .filter(|g| g.restart.shown() && (g.key == here || g.asked.as_deref() == Some(window.as_str())))
            .map(|g| crate::toasts::Restarting {
                can_retry: g.key != crate::daemon::LOCAL || available,
                name: (g.key != here).then(|| if g.key == crate::daemon::LOCAL { "This Mac".to_owned() } else { g.name.clone() }),
                restart: g.restart,
                server: g.key,
            })
            .collect();
        if !self.on_local_server() {
            self.toast_sources.server_restart_available = false;
            self.toast_sources.rollback_offer = None;
            self.toast_sources.rolled_back_to = None;
            self.toast_sources.unreachable = match &self.link {
                Link::Down(reason) => Some(reason.clone()),
                _ => None,
            };
            return;
        }
        let Some((offer, rolled, expected, available, busy)) = super::server::with(|s| {
            (s.watch.rollback_offer.clone(), s.watch.rolled_back_to.clone(), s.watch.restart_expected, s.control.available(), s.busy.is_some())
        }) else {
            return;
        };
        self.toast_sources.server_restart_available = available;
        self.toast_sources.rollback_offer = offer;
        self.toast_sources.rolled_back_to = if connected { rolled } else { None };
        self.toast_sources.unreachable = match &self.link {
            Link::Down(reason) if !expected => Some(reason.clone()),
            _ => None,
        };
        if busy || self.toast_sources.rollback_offer.is_some() {
            self.redraw_in(200, cx);
        }
    }
    /// Settings › General's Server box and the window's notice while a restart waits
    /// (ServerSourceSettings): the words, Restart Server when the client has commands for it, and
    /// why the last restart did not work.
    pub(super) fn server_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        if let Link::Incompatible { server, client } = self.link {
            return self.blocked_box(wheel_proto::Mismatch { server, client }, cx);
        }
        let mut col = div().flex().flex_col().gap_2().p(px(10.)).rounded_md().bg(rgb(BOX)).border_1().border_color(rgb(LINE))
            .child(div().text_color(rgb(crate::server::ORANGE)).child(crate::server::UPDATED));
        let (restarting, problem) = self.restart_progress();
        if self.restart_via() != crate::server::RestartVia::Nothing {
            col = col.child(div().flex().child(button(if restarting { "Restarting…" } else { "Restart Server" }, click(cx, |this| {
                this.restart_server();
            }))));
        }
        if let Some(problem) = problem {
            col = col.child(div().text_xs().text_color(rgb(crate::racks::STOPPED)).child(problem));
        }
        col
    }

    /// The card for a wheeld at another level: the sidebar's mark, which side is behind, both
    /// levels, and the restart when the client can run it.
    fn blocked_box(&self, mismatch: wheel_proto::Mismatch, cx: &mut Context<Self>) -> gpui::Div {
        let machine = crate::directory::groups().iter().find(|g| g.key == self.server()).map_or_else(|| "This Mac".to_owned(), |g| g.name.clone());
        let (title, levels) = if mismatch.server_older() {
            (format!("{machine} needs an update"), format!("wheeld is at level {}. Wheel needs {}.", mismatch.server, mismatch.client))
        } else {
            ("Wheel needs an update".to_owned(), format!("wheeld is at level {}. Wheel is at {}.", mismatch.server, mismatch.client))
        };
        let (restarting, problem) = self.restart_progress();
        let mut col = div().flex().flex_col().items_center().gap_2().px(px(16.)).py(px(20.)).rounded_md().bg(rgb(BOX)).border_1().border_color(rgb(LINE))
            .children(self.symbol(super::sidebar::BLOCKED_ICON, 36., crate::racks::BLOCKED))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).text_center().child(title))
            .child(div().text_xs().text_color(rgb(DIM)).text_center().child(levels));
        if self.restart_via() != crate::server::RestartVia::Nothing {
            let glyph = if restarting { Some(crate::status::arc(crate::racks::WINDOW_BG).into_any_element()) } else { self.symbol("arrow.clockwise", 16., crate::racks::WINDOW_BG) };
            col = col.child(div().id("server-box-restart").tooltip(crate::tooltip::tip(if restarting { "Restarting…" } else if mismatch.server_older() { "Restart to Update" } else { "Restart Server" }))
                .mt(px(6.)).w(px(40.)).h(px(30.)).rounded_md().flex().items_center().justify_center().bg(rgb(crate::racks::BLOCKED)).cursor_pointer()
                .children(glyph)
                .on_mouse_down(MouseButton::Left, click(cx, |this| {
                    this.restart_server();
                })));
        }
        if let Some(problem) = problem {
            col = col.child(div().text_xs().text_color(rgb(crate::racks::STOPPED)).child(problem));
        }
        col
    }

    /// Whether a restart is under way, and why the last one did not work.
    fn restart_progress(&self) -> (bool, Option<String>) {
        let (busy, problem) = super::server::with(|s| (s.busy == Some(crate::server::Op::Restart), s.problem.clone())).unwrap_or((false, None));
        (busy || self.server_restart().blocks(), problem)
    }

    // MARK: The client on disk

    /// The app bundle this executable runs from (`<bundle>.app/Contents/MacOS/<exe>`); a bare
    /// cargo binary has none, and is neither watched for an install nor relaunched.
    fn bundle() -> Option<std::path::PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let bundle = exe.ancestors().nth(3)?;
        (bundle.extension().is_some_and(|e| e == "app")).then(|| bundle.to_path_buf())
    }
    /// When the running executable was last written (unix seconds). An install replaces the
    /// bundle, so this changing means the app on disk is not the one running.
    pub fn executable_stamp() -> Option<u64> {
        Self::bundle()?;
        let exe = std::env::current_exe().ok()?;
        let modified = std::fs::metadata(exe).ok()?.modified().ok()?;
        Some(modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs())
    }
    /// Compare the executable on disk with the one this process started from, at most every 30 s.
    pub fn check_client_update(&mut self) {
        let now = std::time::Instant::now();
        if self.client_checked_at.is_some_and(|at| now.duration_since(at).as_secs() < 30) {
            return;
        }
        self.client_checked_at = Some(now);
        let (Some(started), Some(on_disk)) = (self.launch_stamp, Self::executable_stamp()) else { return };
        let installed = (on_disk != started).then_some(on_disk);
        if installed != self.toast_sources.client_installed {
            self.toast_sources.client_installed = installed;
            self.log(match installed {
                None => "client: installed app matches the running one".into(),
                Some(stamp) => format!("client: a newer app is installed (started {started}, on disk {stamp}); relaunch offered"),
            });
        }
    }
    /// Start the installed app and quit this one. Terminals and agents live in wheeld, so they
    /// stay up through it (ADR-0020). A hidden window only records the ask.
    pub fn relaunch_client(&mut self) {
        let Some(bundle) = Self::bundle() else { return };
        self.log(format!("client: relaunch asked for {}", bundle.display()));
        if self.hidden {
            return;
        }
        if std::process::Command::new("/usr/bin/open").arg("-n").arg(&bundle).status().is_ok_and(|s| s.success()) {
            std::process::exit(0);
        }
    }

    // MARK: Pairing

    pub fn pairing_disabled_reason(&self) -> Option<&'static str> {
        // A server stopped from the menu is stopped, whatever the link says yet (PairingWindow.swift).
        let stopped = super::server::with(|s| s.stopped_by_menu).unwrap_or(false);
        Pairing::disabled_reason(self.link == Link::Up && !stopped, &self.settings.devices)
    }
    /// Open the pairing window and ask for a code; it asks again every four minutes while open.
    pub fn show_pairing_window(&mut self) {
        if self.pairing_disabled_reason().is_some() {
            return;
        }
        for token in self.pairing.open(now_ms()) {
            self.send(&ClientMsg::PairingCancel { req: None, token });
        }
        self.request_pairing_code();
        self.sync_overlay();
    }
    pub fn close_pairing_window(&mut self) {
        for token in self.pairing.close() {
            self.log(format!("pairing window closed: cancelled code {}…", &token[..token.len().min(6)]));
            self.send(&ClientMsg::PairingCancel { req: None, token });
        }
        self.sync_overlay();
    }
    /// The menu bar's Show QR code (PairingRow): ask wheeld how phones reach it, and show the
    /// pairing window on its answer, so a window that never opened Settings acts too.
    pub fn show_pairing_from_menu(&mut self) {
        self.pairing.show_asked = true;
        self.settings_reqs.pairing_remote = self.ask_remote();
    }
    /// wheeld said how phones reach it: the menu bar's ask runs now.
    pub(super) fn pairing_asked(&mut self) {
        if std::mem::take(&mut self.pairing.show_asked) {
            self.show_pairing_window();
        }
    }
    /// Copy a fresh pairing code as a concealed clipboard item, cleared after a minute if unchanged.
    pub fn copy_pairing_code(&mut self) {
        if self.pairing_disabled_reason().is_some() {
            return;
        }
        self.pairing.copy_pending = true;
        self.request_pairing_code();
    }
    /// The code reached the app (the Settings reply handler saw `pairing`): whatever asked for it takes it now.
    pub fn pairing_code_arrived(&mut self, token: &str) {
        if self.pairing.code_arrived(token)
            && let Some(json) = self.settings.devices.pairing_json(now_ms())
        {
            // A new copy replaces the old one, whose minute no longer runs.
            let (old, answer) = super::pairing_copy::copy(token, &json);
            if let Some(old) = old {
                self.send(&ClientMsg::PairingCancel { req: None, token: old });
            }
            self.log(format!("pairing code copied to the clipboard as a concealed item: {answer}"));
        }
    }
    pub fn copy_pairing_image(&mut self) {
        if let Some(json) = self.settings.devices.pairing_json(now_ms()) {
            let copied = crate::appkit::images::copy_qr_image(&json);
            self.log(format!("pairing code image copied to the clipboard: {copied}"));
        }
    }
    /// What the pairing window and the copied code do on a timer: a new code every four minutes,
    /// the window closing after a device connected.
    pub fn tick_pairing(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        if self.pairing.open && self.pairing.refresh_at.is_some_and(|at| now >= at) {
            self.pairing.refresh_at = Some(now + pairing::REFRESH_MS);
            self.request_pairing_code();
        }
        if self.pairing.open && self.pairing.close_at.is_some_and(|at| now >= at) {
            self.close_pairing_window();
        }
        if let Some(next) = self.pairing.next_tick() {
            self.redraw_in(next.saturating_sub(now).max(50), cx);
        }
    }

    // MARK: Drawing

    /// The notices, bottom right over the window. They overlay the grid, so one coming or going
    /// moves nothing under it.
    pub(super) fn toast_stack(&mut self, width: f32, height: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        // Each toast's frame, known only once it is laid out, is kept for the native views' holes.
        // A change draws the window again, after this frame (a refresh during prepaint does nothing),
        // so the next frame cuts it.
        let frames = self.toast_frames.clone();
        let client = cx.entity().downgrade();
        let mut column = div().absolute().left_0().top_0().w(px(width)).h(px(height)).flex().flex_col().items_end().justify_end().gap_2().p(px(14.));
        // Whether each child of the column is a pill, rounded to half its height, or a card.
        let mut pills = vec![];
        let list = self.toasts();
        let more = hidden(&list);
        // Opening lasts while notices are hidden; once they all fit, the next overflow starts folded.
        self.toasts_all &= more.is_some();
        let shown = if self.toasts_all { list.len() } else { LIMIT };
        // hack: every notice shows once opened, so a stack taller than the window runs off its top; scroll it if that happens.
        // The count sits on top of the stack, clear of the window's bottom row.
        if let Some(more) = more {
            pills.push(true);
            let label = if self.toasts_all { "Show fewer".to_owned() } else { more.label() };
            column = column.child(div().id("toast.more").bg(rgb(crate::racks::SURFACE_CARD)).rounded_full().shadow_lg().child(pill_base(label, more.level.colour()))
                .on_mouse_down(MouseButton::Left, click(cx, |this| this.toggle_toasts_all())));
        }
        let now = now_ms();
        let widths = self.toast_widths.clone();
        self.toast_motion.sync(now, &list[..shown.min(list.len())], |slot| widths.borrow().get(slot).copied());
        for item in &self.toast_motion.items {
            let frame = self.toast_motion.frame(item, now);
            // A notice part of the way in or out takes that part of its row, so the ones above
            // move with it instead of jumping.
            let height = self.toast_frame_of(&item.slot).unwrap_or(UNDRAWN);
            let room = if self.reduce_motion { 0. } else { (1. - frame.shown) * (height + GAP) };
            pills.push(item.toast.compact());
            column = column.child(toast_view(item, frame, width, self.reduce_motion, self.toast_widths.clone(), &self.symbols, cx).mt(px(-room)));
        }
        self.toast_widths.borrow_mut().retain(|slot, _| self.toast_motion.items.iter().any(|i| &i.slot == slot));
        if self.toast_motion.moving(now) {
            self.next_frame(window, cx, |client| &mut client.toast_clock);
        }
        column.on_children_prepainted(move |bounds, _, cx| {
            let now: Vec<(Rect, f64)> = bounds.iter().zip(&pills).map(|(b, pill)| {
                let frame = Rect { x: b.origin.x.as_f32(), y: b.origin.y.as_f32(), w: b.size.width.as_f32(), h: b.size.height.as_f32() };
                (frame, f64::from(if *pill { frame.h / 2. } else { CARD_RADIUS }))
            }).collect();
            if *frames.borrow() != now {
                *frames.borrow_mut() = now;
                let client = client.clone();
                cx.defer(move |cx| {
                    let _ = client.update(cx, |_, cx| cx.notify());
                });
            }
        })
    }

    /// How tall the notice in `slot` last drew.
    fn toast_frame_of(&self, slot: &str) -> Option<f32> {
        let at = self.toast_motion.items.iter().position(|i| i.slot == slot)?;
        let frames = self.toast_frames.borrow();
        // The count pill, when there is one, is the column's first child.
        frames.get(at + frames.len().saturating_sub(self.toast_motion.items.len())).map(|(r, _)| r.h)
    }

    /// What `/state` reports of the notices on their way in, out or over.
    pub(super) fn toast_motion_json(&self) -> serde_json::Value {
        let now = now_ms();
        self.toast_motion.items.iter().map(|item| {
            let frame = self.toast_motion.frame(item, now);
            serde_json::json!({"slot": item.slot, "text": item.toast.text, "was": item.was.as_ref().map(|(t, _)| &t.text), "shown": frame.shown, "rolled": frame.rolled, "leaving": frame.leaving})
        }).collect()
    }

    /// The pill on top of the stack: open every notice past the limit, or fold them back.
    pub fn toggle_toasts_all(&mut self) {
        self.toasts_all = !self.toasts_all;
    }

    /// The pairing window: the code, who connected, Copy code and Copy image, and the details.
    pub(super) fn pairing_overlay(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> gpui::Div {
        let now = now_ms();
        let qr_rows = self.settings.devices.pairing_json(now).map(|payload| self.qr_rows(&payload));
        let p = &self.pairing;
        let code: gpui::Div = match qr_rows {
            Some(rows) if !rows.is_empty() => {
                let cell = (190f32 / rows.len() as f32).floor().max(1.);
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
            _ => div().w(px(206.)).h(px(206.)).flex().items_center().justify_center().text_xs().text_color(rgb(DIM)).child("Asking wheeld for a code…"),
        };
        let status = div().flex().items_center().gap_2()
            .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(if p.connected.is_some() { crate::racks::DONE } else { crate::racks::NEEDS_YOU })))
            .child(p.connected.as_ref().map(|n| format!("{n} connected")).unwrap_or_else(|| "Waiting for a device to scan…".into()));
        let link = |label: &str, cx: &mut Context<Self>, act: fn(&mut Client)| div().text_xs().text_color(rgb(crate::racks::ACCENT)).cursor_pointer().child(label.to_owned()).on_mouse_down(MouseButton::Left, click(cx, act));
        let buttons = div().flex().gap_4().child(link("Copy code", cx, |this| this.copy_pairing_code())).child(link("Copy image", cx, |this| this.copy_pairing_image()));
        let details_toggle = link(if p.details_open { "Hide details" } else { "Details" }, cx, |this| this.pairing.details_open = !this.pairing.details_open);
        let mut card = div().w(px(320f32.min(width - 32.))).flex().flex_col().items_center().gap_2().p_4().rounded_md().bg(rgb(PANEL)).border_1().border_color(rgb(LINE)).text_color(rgb(TEXT))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(div().w_full().flex().justify_between().items_center().child(div().font_weight(FontWeight::SEMIBOLD).child("Pair a device"))
                .child(div().px_2().rounded_sm().cursor_pointer().bg(rgb(BOX)).child("×").on_mouse_down(MouseButton::Left, click(cx, |this| this.close_pairing_window()))))
            .child(super::holes::hole(6.)).child(code).child(status).child(buttons).child(details_toggle);
        if p.details_open {
            let info = self.settings.devices.info.as_ref();
            let row = |label: &str, value: String| div().flex().gap_2().text_xs().child(div().w(px(88.)).flex_none().text_color(rgb(DIM)).child(label.to_owned())).child(div().flex_1().min_w(px(0.)).child(value));
            let mut details = div().w_full().flex().flex_col().gap_1().p_2().rounded_sm().bg(rgb(BOX)).border_1().border_color(rgb(LINE)).font_family("Menlo")
                .child(row("Listening", info.and_then(|i| i.listen.clone()).unwrap_or_else(|| "off".into())))
                .child(row("Addresses", info.map(|i| i.addresses.join(", ")).unwrap_or_else(|| "unknown".into())))
                .child(row("Certificate", info.map(|i| format!("sha256 {}…{}", &i.fingerprint[..i.fingerprint.len().min(4)], &i.fingerprint[i.fingerprint.len().saturating_sub(4)..])).unwrap_or_else(|| "unknown".into())))
                .child(row("Problem", info.and_then(|i| i.problem.clone()).unwrap_or_else(|| "none".into())))
                .child(div().h(px(1.)).bg(rgb(LINE)))
                .child(div().flex().items_center().gap_2().text_xs().cursor_pointer().child(checkbox(p.close_on_connect)).child("Close when a device connects")
                    .on_mouse_down(MouseButton::Left, click(cx, |this| this.pairing.close_on_connect = !this.pairing.close_on_connect)))
                .child(div().h(px(1.)).bg(rgb(LINE)));
            for line in &p.events {
                details = details.child(div().text_xs().text_color(rgb(DIM)).child(line.clone()));
            }
            card = card.child(details);
        }
        div().absolute().left_0().top_0().w(px(width)).h(px(height)).bg(rgba(crate::racks::SCRIM_RGBA)).child(super::holes::scrim()).flex().justify_center().items_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(card)
    }

    /// Stands in for a pane that was being drawn when the client last quit unexpectedly, so the
    /// rest opens. Open Anyway draws it for real: if it crashes again, the next launch holds it out again.
    pub(super) fn quarantine_card(&self, pane: &str, kind: &str, cx: &mut Context<Self>) -> gpui::Div {
        let id = pane.to_owned();
        let mut buttons = div().flex().gap_2();
        if let Some(report) = self.quarantine.report.clone() {
            buttons = buttons.child(button("Show Crash Report", click(cx, move |this| this.pending_open = Some(report.to_string_lossy().into_owned()))));
        }
        buttons = buttons.child(button("Open Anyway", click(cx, move |this| this.quarantine.release_pane(&id))));
        div().size_full().flex().flex_col().items_center().justify_center().gap_2().p_6().text_center()
            .child(div().text_color(rgb(DIM)).child("⚠"))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Wheel quit unexpectedly while drawing pane {pane}")))
            .child(div().text_xs().text_color(rgb(DIM)).child(format!("Its other panes and spaces opened as usual. This pane is a {kind} pane.")))
            .child(buttons)
    }
}

/// A tinted rounded button of a notice, before its click handler.
fn pill_base(label: String, tint: u32) -> gpui::Div {
    div().px(px(10.)).py(px(3.)).rounded_full().cursor_pointer().bg(rgba((tint << 8) | 0x2e)).text_xs().font_weight(FontWeight::MEDIUM).text_color(rgb(tint)).child(label)
}

impl Client {
    /// The card for a whole space the last run died drawing, over where its panes would be.
    pub(super) fn quarantine_space_card(&self, space: &str, cx: &mut Context<Self>) -> gpui::Div {
        let id = space.to_owned();
        let mut buttons = div().flex().gap_2();
        if let Some(report) = self.quarantine.report.clone() {
            buttons = buttons.child(button("Show Crash Report", click(cx, move |this| this.pending_open = Some(report.to_string_lossy().into_owned()))));
        }
        buttons = buttons.child(button("Open Anyway", click(cx, move |this| this.quarantine.release_space(&id))));
        div().size_full().flex().flex_col().items_center().justify_center().gap_2().p_6().text_center()
            .child(div().text_color(rgb(DIM)).child("⚠"))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Wheel quit unexpectedly while drawing space {space}")))
            .child(div().text_xs().text_color(rgb(DIM)).child("Its other spaces opened as usual."))
            .child(buttons)
    }
}

/// How far a notice slides as it arrives and leaves, and how far a pill's line rolls.
const SLIDE: f32 = 52.;
const ROLL: f32 = 24.;
/// The column's gap, and the height a notice takes before it has been drawn once.
const GAP: f32 = 8.;
const UNDRAWN: f32 = 38.;
const CARD_RADIUS: f32 = 8.;

/// One notice where its motion has it: a short one with no button as a pill, else a card
/// with the message over its buttons, then the copy icon and the close button.
fn toast_view(item: &Item, frame: Frame, width: f32, reduce: bool, widths: Widths, symbols: &Symbols, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    let toast = &item.toast;
    let live = !frame.leaving;
    let base = div().id(gpui::ElementId::Name(format!("toast.{}", item.slot).into())).relative().max_w(px(460f32.min(width - 28.))).bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).text_color(rgb(crate::racks::TEXT_PRIMARY)).shadow_lg()
        .opacity(frame.shown)
        .top(px(if reduce { 0. } else { (1. - frame.shown) * SLIDE }))
        .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()));
    if toast.compact() {
        let slot = item.slot.clone();
        let measured = widths.clone();
        // The faces keep their own width, so the one in flow measures the pill the new line needs.
        let mut pill = div().flex().overflow_hidden().rounded_full().on_children_prepainted(move |bounds, _, _| {
            if let Some(face) = bounds.first() {
                measured.borrow_mut().insert(slot.clone(), face.size.width.as_f32());
            }
        });
        let rolling = frame.rolled < 1.;
        let shift = |by: f32| px(if reduce { 0. } else { by });
        pill = pill.child(pill_face(toast, live, symbols, cx).flex_none().relative().top(shift((1. - frame.rolled) * ROLL)).opacity(frame.rolled));
        if let Some((was, from)) = item.was.as_ref().filter(|_| rolling) {
            pill = pill.child(pill_face(was, false, symbols, cx).absolute().left_0().top(shift(-frame.rolled * ROLL)).opacity(1. - frame.rolled));
            let to = widths.borrow().get(&item.slot).copied();
            if let (Some(from), Some(to)) = (from, to) {
                pill = pill.w(px(if reduce { from.max(to) } else { from + (to - from) * frame.rolled }));
            }
        }
        return base.rounded_full().flex().child(pill);
    }
    let tint = toast.level.colour();
    let badge = badge(toast);
    let actions = actions(toast, live, cx);
    if let Some((from, deadline)) = toast.countdown {
        // The bar empties from the left as the deadline nears; the seconds left say the same.
        let now = now_ms().clamp(from, deadline);
        let left = ((deadline - now) as f32 / 1000.).ceil() as u64;
        let fraction = if deadline > from { (deadline - now) as f32 / (deadline - from) as f32 } else { 0. };
        return base.w(px(460f32.min(width - 28.))).rounded(px(CARD_RADIUS)).pl(px(12.)).pr(px(8.)).py(px(10.)).flex().items_start().gap(px(10.)).child(badge)
            .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap_2()
                .child(div().flex().justify_between().child(toast.text.clone()).child(div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("{left} s"))))
                .child(div().w_full().h(px(4.)).rounded_full().bg(rgba(crate::racks::FILL_RGBA)).child(div().h_full().w(gpui::relative(fraction)).rounded_full().bg(rgb(tint))))
                .child(actions))
            .child(copy_button(toast, live, symbols, cx));
    }
    // A card takes its full width so the message wraps inside it.
    let mut row = base.w(px(460f32.min(width - 28.))).rounded(px(CARD_RADIUS)).pl(px(12.)).pr(px(8.)).py(px(10.)).flex().items_start().gap(px(10.)).child(badge)
        .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap_2().child(div().child(toast.text.clone())).when(!toast.actions.is_empty(), |column| column.child(actions)));
    if toast.copy {
        row = row.child(copy_button(toast, live, symbols, cx));
    }
    if toast.closable {
        row = row.child(close(toast, live, cx));
    }
    row
}

fn badge(toast: &Toast) -> gpui::Div {
    div().w(px(18.)).h(px(18.)).rounded_full().bg(rgb(toast.level.colour())).flex_none().flex().items_center().justify_center().text_xs().font_weight(FontWeight::BOLD).text_color(rgb(crate::racks::BG_LIST)).child(toast.level.symbol())
}

fn actions(toast: &Toast, live: bool, cx: &mut Context<Client>) -> gpui::Div {
    let mut row = div().flex().flex_wrap().gap(px(6.)).items_center();
    for action in &toast.actions {
        let act = action.act.clone();
        row = row.child(pill_base(action.title.to_string(), toast.level.colour()).when(live, |pill| pill.on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            this.run_toast_action(&act, cx);
            cx.stop_propagation();
            cx.notify();
        }))));
    }
    row
}

fn copy_button(toast: &Toast, live: bool, symbols: &Symbols, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    let copied = toast.text.clone();
    let glyph = wheel_plugin_view::symbols::symbol(symbols, crate::appkit::images::symbol, "doc.on.doc", 12., crate::racks::TEXT_PRIMARY).unwrap_or_else(|| div().text_xs().child("⧉").into_any_element());
    div().id("toast.copy").w(px(22.)).h(px(22.)).rounded_full().flex_none().cursor_pointer().bg(rgba(crate::racks::FILL_RGBA)).flex().items_center().justify_center()
        .tooltip(wheel_plugin_view::tooltip::tip("Copy"))
        .child(glyph)
        .when(live, |x| x.on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            this.log(format!("toast: copied {} characters", copied.chars().count()));
            cx.stop_propagation();
        })))
}

fn close(toast: &Toast, live: bool, cx: &mut Context<Client>) -> gpui::Div {
    let t = toast.clone();
    div().w(px(22.)).h(px(22.)).rounded_full().flex_none().cursor_pointer().bg(rgba(crate::racks::FILL_RGBA)).flex().items_center().justify_center().text_xs().child("×")
        .when(live, |x| x.on_mouse_down(MouseButton::Left, click(cx, move |this| this.dismiss_toast(&t))))
}

/// A pill's one line. A restart under way leads with a spinner and ends with a dot per step.
fn pill_face(toast: &Toast, live: bool, symbols: &Symbols, cx: &mut Context<Client>) -> gpui::Div {
    use crate::restart::Mark;
    let running = toast.steps.iter().any(|(_, mark)| *mark == Mark::Now);
    let mark = if running {
        div().w(px(18.)).flex_none().flex().justify_center().child(wheel_views::status::drawn_arc(crate::racks::NEEDS_YOU))
    } else {
        badge(toast)
    };
    let mut row = div().h(px(36.)).flex().items_center().gap(px(10.)).pl(px(12.)).pr(px(7.)).child(mark).child(div().whitespace_nowrap().child(toast.text.clone()));
    if !toast.steps.is_empty() {
        row = row.child(div().flex().gap(px(4.)).children(toast.steps.iter().map(|(_, mark)| {
            let colour = match mark {
                Mark::Done => crate::racks::DONE,
                Mark::Now | Mark::Failed => crate::racks::NEEDS_YOU,
                Mark::Next => crate::racks::TEXT_TERTIARY,
            };
            div().w(px(5.)).h(px(5.)).rounded_full().bg(rgb(colour))
        })));
    }
    if !toast.actions.is_empty() {
        row = row.child(actions(toast, live, cx));
    }
    if toast.copy {
        row = row.child(copy_button(toast, live, symbols, cx));
    }
    if toast.closable {
        row = row.child(close(toast, live, cx));
    } else {
        row = row.pr(px(14.));
    }
    row
}
