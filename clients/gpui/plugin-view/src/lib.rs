//! A plugin pane's page drawn with GPUI from the tree its Luau script builds (`wheel_luau::tree`):
//! the components, their modifiers and the state a page keeps beside its script. It names no
//! platform: the client that shows the page implements [`PluginClient`], which hands the drawing
//! the hosts and the caches it reads and takes the actions only a platform has (menus, panels,
//! native embeds). Each of those has a default, a placeholder or nothing, so the page draws
//! anywhere GPUI runs (a headless renderer on Linux among them).
pub mod canvas;
pub mod charts;
pub mod controls;
pub mod date;
pub mod draw;
pub mod embeds;
pub mod host;
pub mod images;
pub mod keys;
pub mod scoped;
pub mod select;
#[cfg(feature = "shot")]
pub mod shot;
pub mod symbols;
pub mod timing;
pub mod tooltip;

pub use canvas::CanvasView;
pub use date::DateActions;
pub use draw::{COMPONENTS, ControlSize, Draw, DrawActions, Env, MODIFIERS, el_id, pane_color};
pub use embeds::{Overlay, embed_key};
pub use host::{Entry, Fit, HostActions, Pick, PluginHost, PluginHosts, ScrollMetrics, ScrollTo, fits_shows, inside, takes_focus};
pub use images::{ImageState, Load};
pub use keys::KeyActions;
pub use scoped::{Scoped, recorded};
pub use symbols::{Symbols, tint};

use gpui::{App, Bounds, Context, Pixels};

/// What every drawing module reads.
#[allow(unused_imports)]
pub(crate) mod prelude {
    pub use crate::draw::{ACCENT, BODY, ControlSize, Draw, Env, SECONDARY, el_id, greedy, pane_color, tall};
    pub use crate::host::{HostActions, PluginHost};
    pub use crate::{DateActions, DrawActions, KeyActions};
    pub use crate::{Control, PluginClient, recorded};
    pub use gpui::{Anchor, App, Bounds, ClipboardItem, Context, FocusHandle, FontStyle, FontWeight, HighlightStyle, KeyDownEvent, ListAlignment, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, StrikethroughStyle, StyledText, TextLayout, UnderlineStyle, Window, anchored, canvas, deferred, div, list, prelude::*, px, rgb, rgba};
    pub use gpui_component::input::{Input, InputEvent, InputState};
    pub use std::{cell::RefCell, collections::{BTreeMap, HashMap, HashSet}, ops::Range, rc::Rc};
}
use std::rc::Rc;
use wheel_luau::tree::{ViewNode, ViewTree};

/// gpui-component's bindings and theme in the client's palette: a page's text inputs draw from it.
pub fn init(cx: &mut App) {
    use wheel_gpui_core::racks;
    gpui_component::init(cx);
    let colors = &mut gpui_component::Theme::global_mut(cx).colors;
    // The Racks tokens (HANDOFF.md §3): an input's text, ground, caret, selection and placeholder.
    colors.foreground = gpui::rgb(racks::TEXT_PRIMARY).into();
    colors.background = gpui::rgb(racks::SURFACE_CARD).into();
    colors.caret = gpui::rgb(racks::ACCENT).into();
    colors.selection = gpui::rgba((racks::ACCENT << 8) | 0x55).into();
    colors.muted_foreground = gpui::rgb(racks::TEXT_TERTIARY).into();
}

/// One control as drawn: which pane (or agent) it is in, its id there, and where it lies.
#[derive(Clone, Debug)]
pub struct Control {
    pub agent: String,
    pub id: String,
    pub bounds: Bounds<Pixels>,
}

/// What a page holds of its platform's own embeds (native views, terminals), kept on its host.
pub trait Native: Default + 'static {
    /// Drops the state of embeds `tree` no longer holds with the same component.
    fn prune(&mut self, _tree: &ViewTree) {}
    /// Whether embed `id` lives here.
    fn holds(&self, _id: &str) -> bool {
        false
    }
}

impl Native for () {}

/// The client a page draws in. Every handler the page draws runs on this entity
/// (`cx.listener`), so the page reaches it through these methods.
pub trait PluginClient: Sized + 'static {
    type Native: Native;

    fn plugins(&self) -> &PluginHosts<Self::Native>;
    fn plugins_mut(&mut self) -> &mut PluginHosts<Self::Native>;
    /// Where each control drew this frame, which splits and columns size from.
    fn controls(&self) -> &Rc<Scoped<Control>>;
    fn symbols(&self) -> &Symbols;
    /// Draws an SF Symbol; a platform without them draws none.
    fn rasterize_symbol(name: &str, size: f64, rgba: [f64; 4]) -> Option<(Vec<u8>, f64, f64)> {
        symbols::no_symbols(name, size, rgba)
    }
    fn images(&self) -> &ImageState;
    /// Sends what pane `pane`'s script asked for since it last ran (feeds, actions, copies) on.
    fn drain_plugin(&mut self, pane: &str);
    /// Writes the copies a Button's `copy` action left to the pasteboard.
    fn flush_plugin_copies(&mut self, cx: &mut App);
    /// Gives the keyboard to `key`: a pane, or an embed's key inside one.
    fn focus_pane(&mut self, key: &str);
    /// A press on the text of `pane`'s page began a selection, which ⌘C now copies.
    fn plugin_selecting(&mut self, pane: &str) {
        self.focus_pane(pane);
    }
    /// The pane that holds the window's keyboard.
    fn keyboard_pane(&self) -> Option<&str>;
    fn log(&mut self, line: String);
    /// How many frames the client has drawn, which an embed's layer marks to learn it was drawn this frame.
    fn frames(&self) -> u64;

    /// Builds what pane `pane`'s native embeds draw this frame, before its tree draws `width` wide.
    fn sync_plugin_embeds(&mut self, _pane: &str, _width: f32, _cx: &mut Context<Self>) {}
    /// A Terminal, AgentChat, WebView, Map, Video or VideoStream node. With no platform view
    /// for it, a box naming the component.
    fn draw_embed(_d: &Draw<'_, Self>, n: &ViewNode, outer: Env, _cx: &mut Context<Self>) -> gpui::AnyElement {
        draw::placeholder(n, outer, n.number("height").unwrap_or(160.) as f32)
    }
    /// Opens a menu of `items` at the pointer; a pick runs its [`Pick`] (`HostActions::plugin_menu_chosen`).
    fn plugin_open_menu(&mut self, _pane: &str, _items: Vec<Entry>, _cx: &mut Context<Self>) {}
    /// A click on a Link, or on a link in Markdown text, of pane `pane` with `keys` held: the client opens `url` as it
    /// opens a link in an agent's chat. With no setting of its own, the system's default app.
    fn plugin_open_link(&mut self, _pane: &str, url: &str, _keys: gpui::Modifiers, cx: &mut Context<Self>) {
        cx.open_url(url);
    }
    /// A click on ColorPicker `id`'s well.
    fn plugin_color_open(&mut self, _pane: &str, _id: &str, _cx: &mut Context<Self>) {}
    /// A click on ShareLink `id`.
    fn plugin_share(&mut self, _pane: &str, _id: &str) {}

    /// Node `id`'s `fileImporter` was presented: open the file picker, put each pick on wheeld's machine, and raise `key` with `{paths}` (empty when cancelled; `error` when an upload failed).
    /// `el` as a place files from Finder drop on: `wrapper` holds it, and a drag over it raises the node's `modifiers.<i>.dropDestination.isTargeted`, a drop its `action` with `paths` (on wheeld's machine) and the drop's `x` and `y` in points.
    fn plugin_drop_target(_pane: &str, _id: &str, _i: usize, wrapper: gpui::Div, el: gpui::AnyElement, _cx: &mut Context<Self>) -> gpui::AnyElement {
        gpui::IntoElement::into_any_element(gpui::ParentElement::child(wrapper, el))
    }

    fn plugin_pick_files(&mut self, _pane: &str, _id: &str, _key: &str, _multiple: bool, _types: Vec<String>, _cx: &mut Context<Self>) {}
}
