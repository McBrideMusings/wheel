//! A composer while dictation or voice mode hears this window: the words as they are heard in the draft's
//! place, and the voice's level, the time and Cancel in the button row. The draft itself is not
//! written until the recording is stopped.
use super::*;
use gpui::{HighlightStyle, StyledText};

impl Client {
    /// The recording `agent`'s composer shows here, from the press until its words are the draft's.
    pub(super) fn dictating(&self, agent: &str) -> Option<&crate::dictation::Live> {
        self.speech.dictation.live_for(agent, &self.dictation_key())
    }

    /// The note beside `agent`'s draft: none while its recording shows itself here.
    pub(super) fn composer_note(&self, agent: &str) -> Option<String> {
        if self.speech.dictation.recording_for(agent) && self.dictating(agent).is_some() {
            return None;
        }
        self.dictation_note(agent)
    }

    /// What the draft's place shows while dictating, and where its open words start.
    pub(super) fn dictation_shown(&self, agent: &str) -> Option<(String, usize)> {
        match self.dictating(agent) {
            Some(live) => Some(crate::dictation::shown(&self.draft(agent), live)),
            // Voice mode's words take the draft's place the same way.
            None => self.voice_shown(agent),
        }
    }

    /// The text in the input's place, `height` tall, its end kept in view.
    pub(super) fn dictation_text(&self, agent: &str, placeholder: &str, height: f32) -> Option<gpui::Div> {
        let (text, open) = self.dictation_shown(agent)?;
        let empty = text.is_empty();
        let shown: gpui::SharedString = if empty { placeholder.to_owned().into() } else { text.into() };
        let grey = HighlightStyle { color: Some(rgb(crate::racks::TEXT_TERTIARY).into()), ..Default::default() };
        let faint = if empty { 0..shown.len() } else { open..shown.len() };
        let marks = (!faint.is_empty()).then_some((faint, grey));
        Some(div().h(px(height)).overflow_hidden().flex().flex_col().justify_end().child(
            div().flex_none().min_h(px(height)).pr(px(f32::from(gpui_component::input::RIGHT_MARGIN)))
                .text_size(gpui::rems(wheel_views::composer::COMPOSER_TEXT_REMS)).line_height(gpui::rems(1.25))
                .child(StyledText::new(shown).with_highlights(marks)),
        ))
    }

    /// The button row's middle while recording: the level, the time and Cancel.
    pub(super) fn dictation_row(&mut self, agent: &str, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.speech.dictation.recording_for(agent) {
            return None;
        }
        let live = self.dictating(agent)?;
        let seconds = live.seconds as u32;
        let bars = waveform::waveform(&live.levels, crate::racks::TEXT_PRIMARY);
        let icon = title::symbol(&self.symbols, "xmark", 12., crate::racks::TEXT_PRIMARY).map(IntoElement::into_any_element);
        let cancel = div().id(gpui::ElementId::Name(format!("dictation-discard-{agent}").into())).tooltip(crate::tooltip::tip("Cancel dictation"))
            .relative().flex_none().size(px(composer::ROW_BUTTON)).flex().items_center().justify_center().rounded_full().bg(rgb(crate::racks::SURFACE_RAISED)).cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.cancel_dictation();
                cx.notify();
            }))
            .child(icon.unwrap_or_else(|| div().text_xs().child("×").into_any_element()))
            .child(recorded(agent, "dictation discard", &self.controls));
        Some(div().flex_1().min_w_0().flex().items_center().gap(px(8.)).pl(px(8.))
            .child(bars)
            .child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("{}:{:02}", seconds / 60, seconds % 60)))
            .child(cancel))
    }
}
