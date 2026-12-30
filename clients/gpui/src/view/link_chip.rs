//! A pasted link in the composer and in a sent message: the chip with the page's icon and title,
//! the load that fills them in, and copying a chip as its link.
use super::*;
use crate::view::links as links_view;
use crate::link_chips;
use gpui::{EntityInputHandler as _, ImageSource, img};
use gpui_component::input::{Copy, Cut};
use std::sync::Arc;
use wheel_chat::links;

const ICON: f32 = 14.;

/// The chip's look, the icon the page's own, else a globe.
pub(super) fn link_element(icon: Option<Arc<gpui::RenderImage>>, globe: Option<gpui::AnyElement>, label: &str) -> gpui::AnyElement {
    let tint = gpui::Hsla::from(rgb(crate::racks::ACCENT)).opacity(0.2);
    let icon = match icon {
        Some(image) => Some(img(ImageSource::Render(image)).w(px(ICON)).h(px(ICON)).flex_none().into_any_element()),
        None => globe,
    };
    div().size_full().bg(rgb(crate::racks::SURFACE_CARD)).child(
        div().size_full().rounded(px(5.)).bg(tint).flex().items_center().gap(px(3.)).px(px(2.)).overflow_hidden().whitespace_nowrap()
            .children(icon)
            .child(div().min_w_0().overflow_hidden().text_ellipsis().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(label.to_owned())),
    ).into_any_element()
}

/// What a tag's chip reads: the tag without its edges and the room it keeps for the icon.
fn words(tag: &str) -> String {
    tag.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{2062}' | '\u{2063}')).replace('\u{a0}', " ")
}

impl Client {
    /// Load `url`'s title and icon once: the draft's tags take the title when it arrives, and a
    /// sent message's chip draws both. A link that may be one-time or private is left alone.
    pub(super) fn load_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.link_icons.contains_key(url) || !links::link_previews(url.to_owned()) {
            return;
        }
        self.link_icons.insert(url.to_owned(), None);
        let host = links::link_host(url.to_owned());
        wheel_gpui_core::say!(wheel_gpui_core::applog::area::CHAT, "link: loading {host}");
        let loaded = crate::appkit::link_meta::fetch(url);
        let url = url.to_owned();
        cx.spawn(async move |this, cx| {
            let meta = loaded.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                wheel_gpui_core::say!(wheel_gpui_core::applog::area::CHAT, "link: {host} title {} icon {}", meta.title.is_some(), meta.icon.is_some());
                // Decoded here: a chip in the draft is not drawn again when an image GPUI decodes itself arrives.
                let icon = meta.icon.and_then(|png| gpui::Image::from_bytes(gpui::ImageFormat::Png, png).to_image_data(cx.svg_renderer()).ok());
                this.link_icons.insert(url.clone(), icon);
                if let Some(title) = meta.title {
                    this.link_chips.titled(&url, &title);
                }
                this.kept_rows.get_mut().clear();
                cx.notify();
            });
        })
        .detach();
    }

    /// Load every link `draft` holds a tag for.
    pub(super) fn load_draft_links(&mut self, draft: &str, cx: &mut Context<Self>) {
        for range in link_chips::ranges(draft) {
            if let Some(url) = self.link_chips.url(&draft[range]) {
                self.load_link(&url, cx);
            }
        }
    }

    /// Give `input`'s tags the titles that have arrived, keeping the caret and the undo history.
    /// While text is selected or being composed it waits for a later draw.
    pub(super) fn retitle(&mut self, agent: &str, input: &gpui::Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) {
        let renames = self.link_chips.retitled(&input.read(cx).value());
        if renames.is_empty() {
            return;
        }
        let done = input.update(cx, |state, cx| {
            if state.marked_text_range(window, cx).is_some() || state.selected_text_range(false, window, cx).is_some_and(|s| !s.range.is_empty()) {
                return None;
            }
            let mut cursor = state.cursor();
            for (range, tag) in renames.into_iter().rev() {
                if cursor >= range.end {
                    cursor = cursor - range.len() + tag.len();
                }
                state.replace_range(range, &tag, window, cx);
            }
            state.set_cursor_offset(cursor, cx);
            Some(state.value().to_string())
        });
        if let Some(value) = done {
            self.drafts.insert(self.keys.of(agent), value);
        }
    }

    /// A sent message's chip for `url`; a press opens it as a link in the text does.
    pub(super) fn sent_link(&self, agent: &str, url: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        if !self.link_icons.contains_key(&url) {
            let (client, address) = (cx.entity().downgrade(), url.clone());
            cx.defer(move |cx| {
                client.update(cx, |this, cx| this.load_link(&address, cx)).ok();
            });
        }
        let label = self.link_chips.label(&url);
        let icon = self.link_icons.get(&url).cloned().flatten();
        let globe = title::symbol(&self.symbols, "globe", ICON, crate::racks::TEXT_SECONDARY);
        let agent = agent.to_owned();
        div().id(gpui::ElementId::Name(format!("link-chip-{url}").into())).flex_none().h(px(20.)).max_w_full().cursor_pointer()
            .tooltip(crate::tooltip::tip(&url))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.open_link(&agent, &url, links_view::held(&e.modifiers), cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(link_element(icon, globe, &label))
    }

    /// What the input paints over the link tag `tag`.
    pub(super) fn link_face(&self, tag: &str) -> Option<(Option<Arc<gpui::RenderImage>>, String)> {
        let url = self.link_chips.url(tag)?;
        Some((self.link_icons.get(&url).cloned().flatten(), words(tag)))
    }

    /// Copy or cut in the composer with a chip selected takes its link or pane, not the tag. True
    /// when it did, and the input's own copy must not run.
    fn copy_link(&mut self, agent: &str, cut: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(input) = self.inputs.get(&self.keys.of(agent)).cloned() else { return false };
        let done = input.update(cx, |state, cx| {
            let selected = state.selected_text_range(false, window, cx)?.range;
            let text = state.text_for_range(selected, &mut None, window, cx)?;
            if link_chips::ranges(&text).is_empty() {
                return None;
            }
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.pane_chips.expand(&self.link_chips.expand(&text))));
            if cut {
                state.replace("", window, cx);
            }
            Some(state.value().to_string())
        });
        if let Some(value) = &done
            && cut
        {
            self.drafts.insert(self.keys.of(agent), value.clone());
            self.draft_edited(agent);
        }
        done.is_some()
    }
}

/// `composer` with copy and cut taking a chip's link.
pub(super) fn copying_links(agent: Option<&str>, composer: gpui::Div, cx: &mut Context<Client>) -> gpui::Div {
    let Some(agent) = agent else { return composer };
    let (copy, cut) = (agent.to_owned(), agent.to_owned());
    composer
        .capture_action(cx.listener(move |this, _: &Copy, window, cx| {
            if this.copy_link(&copy, false, window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(move |this, _: &Cut, window, cx| {
            if this.copy_link(&cut, true, window, cx) {
                cx.stop_propagation();
            }
        }))
}
