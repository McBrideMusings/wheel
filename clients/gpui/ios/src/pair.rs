//! Add Remote Host, as the Mac's panel works: one field and one line under it. An https://
//! address, then that host's pairing code, scanned or pasted; a tailnet node's address pairs at
//! once, since the node knows this phone by its Tailscale login. Return adds (ADR-0062). As
//! `apple/iOS/Sources/AddHostView.swift`.
use crate::app::{DEVICE_NAME, Phone};
use gpui::{AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _, px, rgb};
use gpui_component::input::{Input, InputEvent, InputState};
use wheel_gpui_core::{racks, servers};

pub struct PairScreen {
    phone: WeakEntity<Phone>,
    field: Entity<InputState>,
    /// The typed https:// address whose pairing code the field now takes.
    code_for: Option<String>,
    /// What the line under the field says, and whether it is an error.
    line: (String, bool),
    busy: bool,
    /// The text the line's error is about.
    refused: Option<String>,
    /// Opened from home beside the hosts already kept: Cancel closes it.
    adding: bool,
    /// A kept server that refuses this phone, paired again here or forgotten: its index and name.
    again: Option<(usize, String)>,
}

const ADDRESS_HINT: &str = "Type an https:// address";

impl PairScreen {
    pub fn new(phone: WeakEntity<Phone>, adding: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("https://host"));
        cx.subscribe_in(&field, window, |this, field, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.submit(window, cx),
            // An error stays until the text it was about changes.
            InputEvent::Change => {
                if this.line.1 && this.refused.as_deref() != Some(field.read(cx).value().as_ref()) {
                    this.line = (this.hint(), false);
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        field.update(cx, |f, cx| f.focus(window, cx));
        Self { phone, field, code_for: None, line: (ADDRESS_HINT.into(), false), busy: false, refused: None, adding, again: None }
    }

    /// This screen for kept server `server`, named `name`, which refuses this phone.
    pub fn again(mut self, server: usize, name: String) -> Self {
        self.line = (format!("{name} no longer accepts this phone. Type its address."), true);
        self.again = Some((server, name));
        self
    }

    /// Type `text` and press Return, then Scan when `scan`; a check's hook.
    pub fn typed(&mut self, text: &str, scan: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.set_value(text.to_owned(), window, cx));
        self.submit(window, cx);
        if scan && self.code_for.is_some() {
            self.scan(cx);
        }
    }

    /// What to type on this step.
    fn hint(&self) -> String {
        match &self.code_for {
            Some(url) => format!("Paste the pairing code from {}", host_of(url)),
            None => ADDRESS_HINT.into(),
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.field.read(cx).value().trim().to_owned();
        if self.busy {
            return;
        }
        self.refused = Some(text.clone());
        if self.code_for.is_some() {
            return self.pair(text, cx);
        }
        match servers::typed(&servers::load(&servers::default_file()), &text) {
            // The phone takes no ssh:// login, so the line asks only for what it takes.
            Err(error) if error.starts_with("Type an ssh://") => self.line = (ADDRESS_HINT.into(), true),
            Err(error) => self.line = (error, true),
            // The phone runs no ssh.
            Ok(servers::Typed::Ssh(_)) => self.line = (ADDRESS_HINT.into(), true),
            Ok(servers::Typed::Https(url)) => {
                log::info!("wheel-ios: add host: {url}");
                self.code_for = Some(url);
                self.line = (self.hint(), false);
                self.field.update(cx, |f, cx| {
                    f.set_value("", window, cx);
                    f.set_placeholder("Pairing code", window, cx);
                });
            }
            Ok(servers::Typed::Tailnet(url)) => {
                log::info!("wheel-ios: add host: {url}");
                self.line = ("Pairing…".into(), false);
                self.run(cx, move || servers::add(&servers::default_file(), &url, DEVICE_NAME));
            }
        }
        cx.notify();
    }

    /// Pair with the host whose code is `code`, scanned or pasted. The code is never logged.
    pub fn pair(&mut self, code: String, cx: &mut Context<Self>) {
        let code = code.trim().to_owned();
        if code.is_empty() {
            self.line = ("Paste the pairing code first".into(), true);
            return cx.notify();
        }
        log::info!("wheel-ios: pairing with {}", self.code_for.as_deref().unwrap_or("a code's addresses"));
        self.line = ("Pairing…".into(), false);
        let address = self.code_for.clone();
        self.run(cx, move || servers::pair(&servers::default_file(), &code, DEVICE_NAME, address.as_deref()));
    }

    /// Save a host off the main thread; the phone keeps it and this screen closes, or the line says why not.
    fn run(&mut self, cx: &mut Context<Self>, job: impl FnOnce() -> anyhow::Result<servers::Server> + Send + 'static) {
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { job() }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match saved {
                    Ok(server) => {
                        log::info!("wheel-ios: paired with {} ({})", server.label, server.id);
                        let _ = this.phone.update(cx, |phone, cx| phone.paired(server, cx));
                    }
                    Err(e) => {
                        log::error!("wheel-ios: pairing: {e:#}");
                        this.line = (format!("{e:#}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Back from the code to the address typed.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.code_for.take() else { return };
        self.field.update(cx, |f, cx| {
            f.set_value(url, window, cx);
            f.set_placeholder("https://host", window, cx);
        });
        self.line = (ADDRESS_HINT.into(), false);
        self.busy = false;
        cx.notify();
    }

    /// The camera reads the code; its answer comes back as the pick `qr` (`Phone::on_picked`).
    fn scan(&mut self, _cx: &mut Context<Self>) {
        crate::native::scan_qr();
    }
}

/// The host part of an address, for the line under the field.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?']).next().unwrap_or(rest)
}

impl Render for PairScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let safe = window.safe_area_insets();
        let corner = |id: &'static str, label: &'static str| div().id(id).absolute().left_0().top_0().h(px(44.)).px(px(4.)).flex().items_center().text_size(px(17.)).text_color(rgb(racks::ACCENT)).child(label);
        let leading = if self.code_for.is_some() {
            Some(corner("host back", "Back").on_click(cx.listener(|this, _, window, cx| this.back(window, cx))))
        } else if self.adding || self.again.is_some() {
            Some(corner("host cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                let _ = this.phone.update(cx, |phone, cx| {
                    phone.pair = None;
                    phone.repair = None;
                    cx.notify();
                });
            })))
        } else {
            None
        };
        let coded = self.code_for.is_some();
        // Always laid out, so nothing under it moves between the steps.
        let scan = div().id("scan code").h(px(44.)).px(px(16.)).rounded_full().bg(rgb(racks::SURFACE_CONTROL)).flex().flex_row().items_center().gap(px(8.))
            .text_size(px(17.)).text_color(rgb(racks::ACCENT))
            .child(self.phone.upgrade().map(|p| p.read(cx).symbol("qrcode.viewfinder", 17., racks::ACCENT)).unwrap_or_else(|| div().into_any_element()))
            .child("Scan the Code")
            .when(!coded, |d| d.opacity(0.))
            .when(coded, |d| d.on_click(cx.listener(|this, _, _, cx| this.scan(cx))));
        div().size_full().bg(rgb(racks::BG_LIST)).pt(safe.top + px(12.)).px(px(16.)).flex().flex_col().items_center().gap(px(10.))
            .child(div().relative().w_full().h(px(44.)).flex().items_center().justify_center().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).child("Add Remote Host").children(leading))
            .child(div().w_full().h(px(44.)).px(px(12.)).rounded_full().bg(rgb(racks::SURFACE_CONTROL)).flex().items_center().child(Input::new(&self.field).appearance(false)))
            .child(div().w_full().min_h(px(56.)).text_center().text_size(px(racks::size::CAPTION)).text_color(rgb(if self.line.1 { racks::STOPPED } else { racks::TEXT_SECONDARY })).child(self.line.0.clone()))
            .child(scan)
            .children(self.again.clone().map(|(server, name)| {
                div().id("forget server").h(px(44.)).flex().items_center().text_size(px(17.)).text_color(rgb(racks::STOPPED)).child(format!("Forget {name}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.phone.update(cx, |phone, _| phone.ask_forget(server));
                    }))
            }))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_line_names_the_host_typed() {
        assert_eq!(super::host_of("https://mac.example:7420/ws"), "mac.example:7420");
        assert_eq!(super::host_of("mac.example"), "mac.example");
    }
}
