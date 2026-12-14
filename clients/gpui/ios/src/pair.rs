//! Add Remote Host: the pairing code `wheel remote pair` prints goes in one field, and Return
//! pairs over the addresses the code carries. The one line under the field says what to type,
//! then Pairing…, then what went wrong. As `apple/iOS/Sources/AddHostView.swift`'s code step.
use crate::app::{DEVICE_NAME, Phone};
use gpui::{AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render, Styled as _, WeakEntity, Window, div, px, rgb};
use gpui_component::input::{Input, InputEvent, InputState};
use wheel_gpui_core::{racks, servers};

pub struct PairScreen {
    phone: WeakEntity<Phone>,
    field: Entity<InputState>,
    /// What the line under the field says, and whether it is an error.
    line: (String, bool),
    busy: bool,
}

impl PairScreen {
    pub fn new(phone: WeakEntity<Phone>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Pairing code"));
        cx.subscribe_in(&field, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } => this.submit(cx),
            InputEvent::Change => {
                if this.line.1 {
                    this.line = (HINT.into(), false);
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        field.update(cx, |f, cx| f.focus(window, cx));
        Self { phone, field, line: (HINT.into(), false), busy: false }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let code = self.field.read(cx).value().trim().to_owned();
        if code.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.line = ("Pairing…".into(), false);
        log::info!("wheel-ios: pairing with a typed code");
        cx.spawn(async move |this, cx| {
            let paired = cx.background_spawn(async move { servers::pair(&servers::default_file(), &code, DEVICE_NAME, None) }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match paired {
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
}

const HINT: &str = "Paste the code `wheel remote pair` prints";

impl Render for PairScreen {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let safe = window.safe_area_insets();
        div().size_full().bg(rgb(racks::BG_LIST)).pt(safe.top + px(12.)).px(px(16.)).flex().flex_col().gap(px(10.))
            .child(div().h(px(44.)).flex().items_center().justify_center().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).child("Add Remote Host"))
            .child(div().h(px(44.)).px(px(12.)).rounded_full().bg(rgb(racks::SURFACE_CONTROL)).flex().items_center().child(Input::new(&self.field).appearance(false)))
            .child(div().min_h(px(56.)).flex().justify_center().text_size(px(racks::size::CAPTION)).text_color(rgb(if self.line.1 { racks::STOPPED } else { racks::TEXT_SECONDARY })).child(self.line.0.clone()))
    }
}
