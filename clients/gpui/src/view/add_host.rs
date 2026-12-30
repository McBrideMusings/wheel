//! Settings › Connections: the devices found and not yet listed, and the field that adds a host by
//! its address. An https:// address asks for the pairing code in the same field.
use super::*;
use super::fields::FieldId;
use super::settings::{BOX, DIM, LINE, SettingsEdit, TEXT};
use crate::discover::Found;
use crate::racks;
use serde_json::{Value, json};

#[derive(Default)]
pub struct AddHost {
    pub draft: String,
    /// The attempt whose result the field waits for while it connects.
    attempt: Option<u64>,
    error: Option<String>,
    /// The https:// address whose pairing code the field now takes.
    code_for: Option<String>,
    found: Vec<Found>,
    /// Why Tailscale listed nothing.
    note: Option<String>,
    looking: bool,
}

impl AddHost {
    pub(super) fn is_empty(&self) -> bool {
        self.draft.is_empty() && self.attempt.is_none() && self.error.is_none() && self.code_for.is_none()
    }
}

/// A number no other attempt to add a host in this app has, so a window knows its own.
fn next_attempt() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Client {
    /// Add Remote Host…: Settings on the Connections page, the keyboard in the address field.
    pub fn begin_add_server(&mut self) {
        self.close_title_menu();
        self.add_host.error = None;
        self.add_host.code_for = None;
        self.open_settings();
        self.settings_tab(crate::settings::Tab::Connections);
        self.settings_edit = Some(SettingsEdit::HostAddress);
    }

    pub fn cancel_add_host(&mut self) {
        let add = &mut self.add_host;
        (add.draft, add.attempt, add.error, add.code_for) = (String::new(), None, None, None);
    }

    pub(super) fn add_host_placeholder(&self) -> &'static str {
        if self.add_host.code_for.is_some() { "Pairing code" } else { "ssh://me@host, https://host" }
    }

    pub fn commit_add_host(&mut self) {
        if self.add_host.attempt.is_some() {
            return;
        }
        let draft = self.add_host.draft.trim().to_owned();
        if let Some(address) = self.add_host.code_for.clone() {
            if draft.is_empty() {
                self.add_host.error = Some("Paste the pairing code first".into());
                return;
            }
            self.log(format!("add host: pairing with {address}"));
            let attempt = self.start_attempt();
            crate::directory::ask(crate::directory::Ask::Pair { window: self.window_id.clone(), attempt, code: draft, address: Some(address) });
            return;
        }
        match crate::servers::typed(&crate::servers::load(&crate::servers::default_file()), &draft) {
            Err(error) => self.add_host.error = Some(error),
            Ok(crate::servers::Typed::Https(url)) => {
                (self.add_host.code_for, self.add_host.draft, self.add_host.error) = (Some(url), String::new(), None);
            }
            Ok(crate::servers::Typed::Ssh(url) | crate::servers::Typed::Tailnet(url)) => {
                self.log(format!("add host: {url}"));
                let attempt = self.start_attempt();
                crate::directory::ask(crate::directory::Ask::Add { window: self.window_id.clone(), attempt, url });
            }
        }
    }

    fn start_attempt(&mut self) -> u64 {
        let attempt = next_attempt();
        (self.add_host.attempt, self.add_host.error) = (Some(attempt), None);
        attempt
    }

    /// The host asked for was added, and the field empties, or the page says why not.
    pub fn paired(&mut self, attempt: u64, result: Result<String, String>) {
        // A result for an attempt the field no longer waits for (cancelled, or another since)
        // leaves it alone; a host it added is listed all the same.
        if self.add_host.attempt != Some(attempt) {
            self.log(format!("add host: attempt {attempt} ended after the field moved on: {}", result.as_deref().unwrap_or_else(|e| e)));
            return;
        }
        match result {
            Ok(name) => {
                self.cancel_add_host();
                self.log_local(format!("add host: added {name}"));
                self.look_for_hosts();
            }
            Err(error) => {
                self.log(format!("add host: failed: {error}"));
                (self.add_host.attempt, self.add_host.error) = (None, Some(error));
            }
        }
    }

    /// Look for devices again; the next draw starts it (`start_looking`).
    pub(super) fn look_for_hosts(&mut self) {
        self.add_host.looking = false;
        self.add_host_wanted = true;
    }

    pub(super) fn start_looking(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.add_host_wanted) || std::mem::replace(&mut self.add_host.looking, true) {
            return;
        }
        let scratch = !crate::servers::own_home();
        let ids: Vec<String> = crate::directory::groups().into_iter().map(|g| g.id).filter(|id| !id.is_empty()).collect();
        let job = cx.background_executor().spawn(async move {
            crate::discover::look(&crate::servers::load(&crate::servers::default_file()), ids, scratch)
        });
        cx.spawn(async move |this, cx| {
            let (found, note) = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(note) = &note {
                    this.log(format!("add host: {note}"));
                }
                this.log(format!("add host: found {}", found.iter().map(|f| format!("{}={}", f.name, f.address.as_deref().unwrap_or("no wheel"))).collect::<Vec<_>>().join(" ")));
                (this.add_host.found, this.add_host.note, this.add_host.looking) = (found, note, false);
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn add_host_state(&self) -> Value {
        let add = &self.add_host;
        json!({"draft": add.draft, "busy": add.attempt.is_some(), "error": add.error, "code_for": add.code_for, "looking": add.looking, "note": add.note,
            "found": add.found.iter().map(|f| json!({"name": f.name, "via": f.via, "system": f.system, "address": f.address})).collect::<Vec<_>>()})
    }

    /// Found devices: a plus adds one; one with no Wheel is greyed and says so.
    pub(super) fn found_hosts(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let looking = self.add_host.looking;
        let found = self.add_host.found.clone();
        let heading = div().flex().items_center().gap_2().pt_2().child(div().flex_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(rgb(DIM)).child(if looking { "LOOKING…" } else { "FOUND" }))
            .child(div().id("look-again").size(px(24.)).flex().items_center().justify_center().rounded_md().cursor_pointer().hover(|d| d.bg(rgb(BOX))).tooltip(crate::tooltip::tip("Look again"))
                .children(self.symbol("arrow.clockwise", 13., if looking { DIM } else { TEXT }))
                .on_mouse_down(MouseButton::Left, super::settings::click(cx, |c| c.look_for_hosts())));
        let mut rows = div().flex().flex_col().child(heading);
        rows = rows.children(self.add_host.note.clone().map(|note| div().py_2().text_xs().text_color(rgb(DIM)).child(note)));
        for f in found {
            let mut about: Vec<&str> = f.system.into_iter().collect();
            about.push(f.via);
            about.push(if f.address.is_some() { "running Wheel" } else { "no Wheel found" });
            let mut add = div().size(px(24.)).flex_none().flex().items_center().justify_center().rounded_md();
            if let Some(address) = f.address.clone() {
                let id = gpui::SharedString::from(format!("add-{}", f.name));
                rows = rows.child(self.found_row(&f.name, &about.join(" · "), false, add.id(id).cursor_pointer().bg(rgb(BOX)).tooltip(crate::tooltip::tip("Add"))
                    .children(self.symbol("plus", 13., TEXT))
                    .on_mouse_down(MouseButton::Left, super::settings::click(cx, move |c| {
                        c.cancel_add_host();
                        c.add_host.draft = address.clone();
                        c.settings_edit = Some(SettingsEdit::HostAddress);
                        c.commit_add_host();
                    }))));
            } else {
                add = add.child("");
                rows = rows.child(self.found_row(&f.name, &about.join(" · "), true, add));
            }
        }
        rows
    }

    fn found_row(&mut self, name: &str, about: &str, grey: bool, action: impl IntoElement) -> gpui::Div {
        let color = if grey { racks::TEXT_TERTIARY } else { TEXT };
        div().flex().items_center().gap_3().py_2().border_b_1().border_color(rgb(LINE))
            .child(div().w(px(20.)).flex_none().flex().justify_center().children(self.symbol("server.rack", 15., color)))
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(div().text_color(rgb(color)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(name.to_owned()))
                .child(div().text_xs().text_color(rgb(if grey { racks::TEXT_TERTIARY } else { DIM })).child(about.to_owned())))
            .child(action)
    }

    /// The field, and under it what it is waiting for or the whole of why it failed.
    pub(super) fn add_host_field(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let submit = div().id("add-host-submit").size(px(28.)).flex_none().flex().items_center().justify_center().rounded_md().cursor_pointer().bg(rgb(BOX)).tooltip(crate::tooltip::tip("Add"))
            .children(self.symbol("plus", 13., if self.add_host.draft.trim().is_empty() || self.add_host.attempt.is_some() { DIM } else { TEXT }))
            .on_mouse_down(MouseButton::Left, super::settings::click(cx, |c| {
                if !c.add_host.draft.trim().is_empty() {
                    c.commit_add_host();
                }
            }));
        let add = &self.add_host;
        let editing = self.settings_edit == Some(SettingsEdit::HostAddress);
        let host = add.code_for.as_deref().and_then(wheel_proto::hosts::host_of);
        let (line, color) = match (add.attempt.is_some(), &add.error, host) {
            (true, _, None) => ("Connecting…".to_owned(), DIM),
            (true, _, Some(_)) => ("Pairing…".to_owned(), DIM),
            (false, Some(e), _) => (e.clone(), racks::STOPPED),
            (false, None, Some(host)) => (format!("Paste the pairing code from {host}"), DIM),
            (false, None, None) => (String::new(), DIM),
        };
        let input = self.fields.get(&FieldId::HostAddress).map(|_| self.field_element(&FieldId::HostAddress, &self.add_host.draft).into_any_element());
        let field = div().flex_1().min_w(px(0.)).px_2().py(px(5.)).rounded_md().bg(rgb(racks::BG_PANE)).border_1().border_color(rgb(if editing { racks::ACCENT } else { LINE }))
            .flex().items_center().cursor_text()
            .on_mouse_down(MouseButton::Left, super::settings::click(cx, |c| c.settings_edit = Some(SettingsEdit::HostAddress)))
            .children(input.map(|i| div().flex_1().min_w(px(0.)).child(i)));
        // Room for two lines is always there, so nothing moves when an error arrives.
        div().flex().flex_col().gap_1().pt_2().child(div().flex().items_center().gap_3().child(field).child(submit))
            .child(div().min_h(px(34.)).text_xs().text_color(rgb(color)).child(line))
    }
}
