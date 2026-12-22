//! A plugin pane's WheelUI tree drawn by GPUI (wheel-4d1o.2): Column, Row, Text, Divider, Button,
//! TextField, List, Icon, Image, Link, ProgressView, Card and their modifiers, with the defaults
//! WheelUI's `Basics.swift` and `Modifiers.swift` give them; `controls.rs` draws the rest.
//! A name outside `COMPONENTS` that neither draws shows the warning mark; one inside it draws nothing.
use crate::prelude::*;
use serde_json::{Map, Value as Json};
use wheel_luau::tree::{ViewNode, ViewTree, ancestors, child_id, relative_axes, text as json_text};

/// SwiftUI's `.body` size on macOS, what a page with no `font` modifier reads in.
pub const BODY: f32 = 13.;
/// Swift's `.secondary` and `.tertiary` label colours in the dark appearance.
pub const SECONDARY: u32 = 0xffffff8c;
const TERTIARY: u32 = 0xffffff40;
pub const ACCENT: u32 = 0x0a84ff;
/// The fill a lit hover highlight draws: `.primary` at 0.16.
const HIGHLIGHT: u32 = 0xffffff29;

/// Every component name this client draws, here and in `controls.rs`. The gallery
/// (`plugins/gallery/panes/gallery.luau`) shows each one; the test below holds the two together.
pub const COMPONENTS: &[&str] = &[
    "AgentChat", "Alert", "AudioPlayer", "Button", "Canvas", "Card", "Chart", "CheckBox", "ChoicePicker", "ColorPicker", "Column",
    "ConfirmationDialog", "DateTimeInput", "Divider", "Form", "Gauge", "Grid", "GridRow", "HSplitView", "Icon", "Image", "LabeledContent", "LazyVGrid",
    "Link", "List", "Map", "Menu", "Modal", "NavigationSplitView", "NavigationStack", "PasteButton", "Popover", "ProgressView", "Row",
    "Section", "ShareLink", "Slider", "Spacer", "Stepper", "Table", "Tabs", "Terminal", "Text", "TextField", "Toolbar", "Unsupported", "VSplitView",
    "Video", "VideoStream", "ViewThatFits", "WebView", "ZStack",
];

/// Every modifier name `Draw::modifier` applies; any other draws the warning marker.
pub const MODIFIERS: &[&str] = &[
    "accessibilityAddTraits", "accessibilityLabel", "animation", "aspectRatio", "background", "clipShape", "containerRelativeFrame", "contextMenu", "controlSize", "disabled", "draggable", "dropDestination", "fileImporter", "fixedSize", "focusable", "focused", "font", "fontWeight", "foregroundStyle", "frame",
    "gesture", "help", "highPriorityGesture", "hoverEffect", "ignoresSafeArea", "keyboardShortcut", "layoutPriority", "lineLimit", "monospacedDigit", "multilineTextAlignment", "offset", "onExitCommand", "onGeometryChange", "onHover",
    "onKeyPress", "onTapGesture", "opacity",
    "overlay", "padding", "pointerStyle", "resizable", "safeAreaInset", "scaledToFill", "scaledToFit", "simultaneousGesture", "textCase", "textFieldStyle", "textSelection", "tint", "tracking", "truncationMode",
];

/// An `edges` name `ignoresSafeArea` takes, as SwiftUI's `Edge.Set` names them.
fn safe_area_edge(e: &str) -> bool {
    matches!(e, "top" | "bottom" | "leading" | "trailing" | "horizontal" | "vertical" | "all")
}

/// A colour a modifier may give: a name, or a CSS colour (`#rgb`, `#rrggbbaa`, `rgb()`, `rgba()`), (`paneColor`, Modifiers.swift), as RGBA in the dark
/// appearance the app draws in; None for any other name, which shows the warning marker.
pub fn pane_color(name: &str) -> Option<u32> {
    let rgb = |c: u32| (c << 8) | 0xff;
    Some(match name {
        "primary" => 0xffffffd9,
        "secondary" => SECONDARY,
        "tertiary" => TERTIARY,
        "black" => 0x000000ff,
        "white" => 0xffffffff,
        "tint" | "accentColor" => rgb(ACCENT),
        "separator" => 0xffffff1a,
        "windowBackground" => rgb(0x323232),
        "controlBackground" | "textBackground" => rgb(0x1e1e1e),
        other => match crate::symbols::tint(Some(other)) {
            Some(c) => rgb(c),
            None => {
                let [r, g, b, a] = wheel_luau::canvas::css_rgba(other)?;
                let byte = |v: f64| (v * 255.).round() as u32;
                (byte(r) << 24) | (byte(g) << 16) | (byte(b) << 8) | byte(a)
            }
        },
    })
}

/// A weight name (`fontWeight` in Modifiers.swift); anything else is regular.
pub fn weight(name: Option<&str>) -> FontWeight {
    FontWeight(match name {
        Some("ultraLight") => 100.,
        Some("thin") => 200.,
        Some("light") => 300.,
        Some("medium") => 500.,
        Some("semibold") => 600.,
        Some("bold") => 700.,
        Some("heavy") => 800.,
        Some("black") => 900.,
        _ => 400.,
    })
}

/// A SwiftUI text style's size and weight on macOS.
fn text_style(name: &str) -> Option<(f32, f32)> {
    Some(match name {
        "largeTitle" => (26., 400.),
        "title" => (22., 400.),
        "title2" => (17., 400.),
        "title3" => (15., 400.),
        "headline" => (13., 700.),
        "subheadline" => (11., 400.),
        "body" => (13., 400.),
        "callout" => (12., 400.),
        "footnote" | "caption" | "caption2" => (10., 400.),
        _ => return None,
    })
}

/// A Material icon name WheelUI maps to an SF Symbol; any other name is an SF Symbol's own.
fn symbol_name(name: &str) -> &str {
    match name {
        "check" => "checkmark",
        "close" => "xmark",
        "add" => "plus",
        "delete" => "trash",
        "edit" => "pencil",
        "home" => "house",
        "search" => "magnifyingglass",
        "settings" => "gearshape",
        "info" => "info.circle",
        "warning" => "exclamationmark.triangle",
        "play" => "play.fill",
        "pause" => "pause.fill",
        "refresh" => "arrow.clockwise",
        "send" => "paperplane",
        "share" => "square.and.arrow.up",
        other => other,
    }
}

/// `padding`'s argument as top, trailing, bottom, leading: a number for every side, `[v, h]`,
/// `[t, r, b, l]`, or a table of sides; None for any other shape.
pub fn padding(arg: &Json) -> Option<[f32; 4]> {
    let n = |v: &Json| v.as_f64().map(|f| f as f32);
    match arg {
        Json::Number(_) => n(arg).map(|v| [v; 4]),
        Json::Array(a) if a.len() == 2 => Some([n(&a[0])?, n(&a[1])?, n(&a[0])?, n(&a[1])?]),
        Json::Array(a) if a.len() == 4 => Some([n(&a[0])?, n(&a[1])?, n(&a[2])?, n(&a[3])?]),
        Json::Object(d) => {
            let side = |k: &str, axis: &str| d.get(k).and_then(n).or_else(|| d.get(axis).and_then(n)).unwrap_or(0.);
            Some([side("top", "vertical"), side("trailing", "horizontal"), side("bottom", "vertical"), side("leading", "horizontal")])
        }
        _ => None,
    }
}

/// A `controlSize`: how large a control draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlSize {
    Regular,
    Small,
    Mini,
}

/// What a node's children inherit from it, as SwiftUI's environment carries it: the parts a GPUI
/// div cannot pass down itself.
#[derive(Clone, Copy)]
pub struct Env {
    /// The colour and size an Icon's symbol is drawn in.
    pub color: u32,
    pub size: f32,
    pub disabled: bool,
    /// The parent lays its children out in a row, so a greedy width grows along the row.
    pub in_row: bool,
    /// Inside a Form, where a picker shows its label and a Section its grouped box.
    pub in_form: bool,
    /// A `textFieldStyle` of `plain` around it: a TextField draws no bezel.
    pub plain_fields: bool,
    /// Laid out with nothing proposed, as a ViewThatFits measures its children: a frame takes its ideal size.
    pub ideal: bool,
    /// A `controlSize` around it: `regular`, `small` or `mini`.
    pub control: ControlSize,
    /// A `tint` around it: the fill of a primary Button.
    pub tint: Option<u32>,
}

/// One draw of one pane's tree.
pub struct Draw<'a, C: PluginClient> {
    pub pane: &'a str,
    pub tree: &'a ViewTree,
    pub host: &'a PluginHost<C::Native>,
    pub controls: &'a Rc<crate::Scoped<crate::Control>>,
    pub symbols: &'a crate::Symbols,
    /// The width the page is drawn at: a Table drops its `wide` columns under 640 pt.
    pub width: f32,
    /// The images wheeld has sent: an Image of a file asks for its bytes here.
    pub images: &'a crate::images::ImageState,
}

impl<'a, C: PluginClient> Draw<'a, C> {
    /// Pane `pane`'s tree, held by `host`, drawn `width` wide in `client`.
    pub fn new(client: &'a C, pane: &'a str, host: &'a PluginHost<C::Native>, width: f32) -> Self {
        Self { pane, tree: &host.pane.tree, host, controls: client.controls(), symbols: client.symbols(), width, images: client.images() }
    }

    /// SF Symbol `name` as the client draws it, `size` points in colour `color` (0xrrggbb).
    pub fn symbol(&self, name: &str, size: f32, color: u32) -> Option<gpui::AnyElement> {
        crate::symbols::symbol(self.symbols, C::rasterize_symbol, name, size, color)
    }
}

/// A box naming `n`'s component, where a platform has no view for it, `height` tall.
pub fn placeholder(n: &ViewNode, outer: Env, height: f32) -> gpui::AnyElement {
    // The name is a small caption in the corner: a page often lays a control card over an embed (a
    // ZStack), and a centred name would draw through the card's content.
    greedy(div(), outer).h(px(height)).flex().items_end().justify_end().p_1().rounded_md().border_1().border_color(rgba(0xffffff40))
        .text_color(rgba(SECONDARY)).text_xs().child(n.component.clone()).into_any_element()
}

pub fn el_id(pane: &str, id: &str, tag: &str) -> gpui::ElementId {
    gpui::ElementId::Name(format!("plugin-{pane}-{id}-{tag}").into())
}

/// Takes the width it is offered: along the row in a Row, across the column in a Column. A
/// stretch, not a percentage: a percentage of a parent its content sizes resolves to nothing.
pub fn greedy(d: gpui::Div, env: Env) -> gpui::Div {
    if env.in_row { d.flex_1().min_w_0() } else { d.self_stretch().min_w_0() }
}

/// Takes the height left by its siblings in a column, or the row's height in a row: what a node
/// that fills (`ViewTree::fills`) does in its stack, as a VStack holding a List does.
pub fn tall(d: gpui::Div, env: Env) -> gpui::Div {
    if env.in_row { d.self_stretch().min_h_0() } else { d.flex_1().min_h_0() }
}

/// Whether node `n` takes the width it is offered, as its SwiftUI view does: a Column or ZStack holding a
/// child that does, a `resizable` Image, a Card, a Canvas, an embed of a pane, a field, a horizontal Divider, a List, a LazyVGrid, a bar, and a Row
/// holding a justify spacer. A `Spacer` takes the width in a Row, but leaves a Column holding it as narrow as SwiftUI's VStack.
pub fn takes_width(tree: &ViewTree, n: &ViewNode) -> bool {
    match n.component.as_str() {
        "Column" | "ZStack" => n.parts().into_iter().filter_map(|id| tree.node(id)).any(|k| k.component != "Spacer" && wide(tree, k)),
        "Spacer" => true,
        "Image" => resizable(n),
        "Card" | "Canvas" | "Terminal" | "AgentChat" | "WebView" | "Map" | "Video" | "VideoStream" | "TextField" | "List" | "ViewThatFits" | "Table" | "Form" | "Section" | "LabeledContent" | "LazyVGrid" | "Slider" | "Tabs" | "Chart" | "Toolbar" | "NavigationSplitView" | "NavigationStack" | "HSplitView" | "VSplitView" => true,
        "Button" => n.parts().first().and_then(|id| tree.node(id)).is_some_and(|k| wide(tree, k)),
        "Gauge" => !matches!(n.string("style"), Some("accessoryCircular" | "accessoryCircularCapacity")),
        "Divider" => n.string("axis") != Some("vertical"),
        "ProgressView" => n.number("value").is_some(),
        "Row" => match n.string("justify").unwrap_or("start") {
            "spaceBetween" => n.parts().len() > 1,
            j => matches!(j, "start" | "center" | "end" | "spaceEvenly" | "spaceAround"),
        },
        _ => false,
    }
}

/// Whether node `n` with its modifiers takes the width it is offered: its own greed, then each
/// frame's (a `width` or a horizontal `containerRelativeFrame` hugs, a `maxWidth` of infinity takes it), as
/// `Draw::modify` folds them.
pub fn wide(tree: &ViewTree, n: &ViewNode) -> bool {
    n.modifiers().fold(takes_width(tree, n), |w, m| match m.get("frame").and_then(Json::as_object) {
        Some(d) if d.get("maxWidth").and_then(Json::as_str) == Some("infinity") => true,
        Some(d) if d.contains_key("width") => false,
        _ if m.get("containerRelativeFrame").and_then(relative_axes).is_some_and(|(h, _)| h) => false,
        _ => w,
    })
}

pub trait DrawActions: PluginClient {
    /// Previewed plugin pane `pane`'s tree drawn `w` × `h`, or None when it is not previewed.
    fn plugin_element(&mut self, pane: &str, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.flush_plugin_copies(cx);
        self.sync_plugin_fields(pane, window, cx);
        self.commit_idle_dates(pane, cx);
        self.sync_plugin_focus(pane, cx);
        let w = self.plugins().get(pane)?.width.unwrap_or(w);
        self.sync_plugin_embeds(pane, w, cx);
        let host = self.plugins().get(pane)?;
        host.lit.borrow_mut().clear();
        host.select.begin();
        host.shortcuts.borrow_mut().clear();
        host.drawn.set(w);
        host.viewport.set(h);
        host.drew.frames.set(host.drew.frames.get() + 1);
        let d = Draw::new(self, pane, host, w);
        let env = Env { color: 0xffffffd9, size: BODY, disabled: false, in_row: false, in_form: false, plain_fields: false, ideal: false, control: ControlSize::Regular, tint: None };
        let mut page = div().flex().flex_col().w(px(w)).text_size(px(BODY)).line_height(gpui::relative(1.23)).text_color(rgba(env.color));
        if let Some(error) = host.pane.error() {
            page = page.child(div().p_2().text_color(rgba(pane_color("red").unwrap())).child(d.page_words("#error", error.to_owned())));
        }
        if let Some(root) = host.pane.tree.root() {
            page = page.child(d.node(root, env, cx));
        }
        let fills = host.pane.fills_pane();
        let body = if fills {
            page.h(px(h)).overflow_hidden().into_any_element()
        } else {
            div().id(el_id(pane, "root", "scroll")).w(px(w)).h(px(h)).overflow_y_scroll().track_scroll(&host.scroll).child(page).into_any_element()
        };
        Some(div().relative().w(px(w)).h(px(h)).child(body).children(d.overlays(cx)).child(crate::select::pointer(pane, &host.select, cx.weak_entity())).into_any_element())
    }

    /// Gives each TextField of `pane`'s tree an input, and the script's value when it changed.
    fn sync_plugin_fields(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
        host.prune_view_state();
        let mut fields: Vec<(String, u64, String, String, Option<String>)> = host.pane.tree.all().filter(|n| n.component == "TextField")
            .map(|n| (n.id.clone(), n.serial, n.value().map(json_text).unwrap_or_default(), n.string("label").unwrap_or("").to_owned(), n.string("variant").map(str::to_owned)))
            .collect();
        // A filterable ChoicePicker's filter is the view's own text, kept as typed (`#filter`).
        for n in host.pane.tree.all().filter(|n| n.component == "ChoicePicker" && n.bool("filterable") == Some(true)) {
            let id = format!("{}#filter", n.id);
            let typed = host.fields.get(&id).map(|(_, _, t)| t.clone()).unwrap_or_default();
            fields.push((id, n.serial, typed, "Filter".into(), None));
        }
        host.fields.retain(|id, (serial, _, _)| fields.iter().any(|(i, s, ..)| i == id && s == serial));
        for (id, serial, value, label, variant) in fields {
            let host = self.plugins_mut().get_mut(pane).unwrap();
            let input = match host.fields.get(&id) {
                Some((_, input, synced)) if *synced == value => continue,
                Some((_, input, _)) => input.clone(),
                None => {
                    let long = variant.as_deref() == Some("longText");
                    let masked = variant.as_deref() == Some("obscured");
                    // `masked` asserts a single-line input, so a long text field never calls it.
                    let input = cx.new(|cx| {
                        let state = InputState::new(window, cx).multi_line(long).placeholder(label);
                        if masked { state.masked(true) } else { state }
                    });
                    let (pane, node) = (pane.to_owned(), id.clone());
                    cx.subscribe_in(&input, window, move |this: &mut Self, input, event: &InputEvent, _, cx| {
                        if let InputEvent::Change = event {
                            let text = input.read(cx).value().to_string();
                            if let Some((_, _, synced)) = this.plugins_mut().get_mut(&pane).and_then(|h| h.fields.get_mut(&node)) {
                                if *synced == text {
                                    return;
                                }
                                *synced = text.clone();
                            }
                            if !node.ends_with("#filter") {
                                this.plugin_set(&pane, &node, Json::String(text), cx);
                            }
                            cx.notify();
                        }
                    })
                    .detach();
                    input
                }
            };
            input.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.insert(value.clone(), window, cx);
            });
            self.plugins_mut().get_mut(pane).unwrap().fields.insert(id, (serial, input, value));
        }
    }
}

impl<C: PluginClient> DrawActions for C {}

impl<C: PluginClient> Draw<'_, C> {
    pub fn kids<'n>(&'n self, ids: impl IntoIterator<Item = &'n str>) -> Vec<&'n ViewNode> {
        ids.into_iter().filter_map(|id| self.tree.node(id)).collect()
    }

    /// Node `n` with its modifiers, as WheelUI's `PaneNodeView` wraps it.
    pub fn node(&self, n: &ViewNode, env: Env, cx: &mut Context<C>) -> gpui::AnyElement {
        // A page nests as deep as its author writes it, one level here costs up to ~430 KB of stack
        // unoptimized, and GPUI may already be drawing on a 2 MB stacksafe segment (always on iOS).
        stacker::maybe_grow(1024 * 1024, 8 * 1024 * 1024, || self.node_here(n, env, cx))
    }

    fn node_here(&self, n: &ViewNode, env: Env, cx: &mut Context<C>) -> gpui::AnyElement {
        self.host.drew.built.set(self.host.drew.built.get() + 1);
        // What the node's own modifiers set for everything inside it.
        let mut inner = env;
        for m in n.modifiers() {
            let Some((name, arg)) = m.iter().next() else { continue };
            match name.as_str() {
                "foregroundStyle" => if let Some(c) = arg.as_str().and_then(pane_color) { inner.color = c },
                "font" => if let Some((size, _)) = font_of(arg) { inner.size = size },
                "disabled" if arg.as_bool() == Some(true) => inner.disabled = true,
                "textFieldStyle" => if let Some(style) = arg.as_str() { inner.plain_fields = style == "plain" },
                "tint" => if let Some(c) = arg.as_str().and_then(pane_color) { inner.tint = Some(c) },
                "controlSize" => inner.control = match arg.as_str() { Some("small") => ControlSize::Small, Some("mini") => ControlSize::Mini, _ => ControlSize::Regular },
                _ => {}
            }
        }
        // Inside the node's own wrapper, a column, a greedy piece stretches across; only the wrapper sits in the parent.
        let kind = COMPONENTS.iter().copied().find(|c| *c == n.component).unwrap_or("Unsupported");
        let pane: std::rc::Rc<str> = self.pane.into();
        let body = crate::timing::span(&pane, Some(kind), || self.component(n, Env { in_row: false, ..inner }, Env { in_row: false, ..env }, cx));
        let (modified, wide, fills) = self.modify(n, body, env, cx);
        // A borderless Button lights up under the pointer unless a `hoverEffect` modifier says otherwise.
        let lit = n.component == "Button" && n.string("variant") == Some("borderless") && !n.modifiers().any(|m| m.contains_key("hoverEffect")) && !inner.disabled;
        let outer = |d: gpui::Div| {
            let d = if wide { greedy(d, env) } else { d };
            if fills { tall(d, env) } else { d }
        };
        // Inside the hover highlight, itself a column, the node stretches across it rather than along the parent's row.
        let place = if lit { Env { in_row: false, ..env } } else { env };
        let wrapped = div().relative().flex().flex_col().items_start();
        let wrapped = if wide { greedy(wrapped, place) } else { wrapped };
        let wrapped = if fills { tall(wrapped, place) } else { wrapped };
        let wrapped = wrapped.child(modified).child(recorded(self.pane, &n.id, self.controls))
            .children(self.container_probe(n, env, cx));
        // A disabled node and everything in it ignores the pointer, as SwiftUI's `disabled` does.
        let wrapped = if inner.disabled && !env.disabled { wrapped.child(div().id(el_id(self.pane, &n.id, "disabled")).absolute().inset_0().occlude()) } else { wrapped };
        // A borderless Button takes its click across its frame and padding, the box its hover lights, not only on its label.
        let pressed = n.component == "Button" && n.string("variant") == Some("borderless") && !inner.disabled;
        let drawn = match (lit, pressed) {
            (true, _) => self.press(n, self.highlight(n, "hover", outer(div().flex().flex_col().items_start()), false, cx).child(wrapped), pressed, cx),
            (false, true) => self.press(n, wrapped.id(el_id(self.pane, &n.id, "press")), true, cx),
            (false, false) => wrapped.into_any_element(),
        };
        crate::timing::timed(pane, Some(kind), drawn)
    }

    /// `d`, taking Button `n`'s click when `pressed`.
    fn press(&self, n: &ViewNode, d: gpui::Stateful<gpui::Div>, pressed: bool, cx: &mut Context<C>) -> gpui::AnyElement {
        if !pressed {
            return d.into_any_element();
        }
        let (pane, id) = (self.pane.to_owned(), n.id.clone());
        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
            this.plugin_taken(&pane);
            this.plugin_press(&pane, &id, cx);
            cx.notify();
        })).into_any_element()
    }

    /// `d` as WheelUI's `HoverHighlight` draws node `n`'s hover: a rounded fill while the pointer
    /// is over it (GPUI's own `hover` style, read from the pointer on every paint) or a check holds
    /// one there (`hover_held`), never while `disabled`. The pointer entering or leaving repaints the
    /// view, which GPUI does not do for a cached one. No hover state is kept here: a node id names
    /// a different node once the script's list changes, so a kept flag stays lit on the wrong one.
    /// Each node lit by a check is noted in the host's `lit`.
    fn highlight(&self, n: &ViewNode, tag: &str, d: gpui::Div, disabled: bool, cx: &mut Context<C>) -> gpui::Stateful<gpui::Div> {
        let lit = !disabled && self.tree.hover_held.as_deref() == Some(n.id.as_str());
        if lit {
            self.host.lit.borrow_mut().insert(n.id.clone());
        }
        d.id(el_id(self.pane, &n.id, tag)).rounded(px(6.)).when(lit, |d| d.bg(rgba(HIGHLIGHT))).when(!disabled, |d| d.hover(|s| s.bg(rgba(HIGHLIGHT))))
            .on_hover(cx.listener(|_, _: &bool, _, cx| cx.notify()))
    }

    /// A `Text{markdown = true}`: its inline runs, as WheelUI reads them with
    /// `.inlineOnlyPreservingWhitespace`; a click on a link opens it.
    fn markdown_text(&self, n: &ViewNode, raw: &str, cx: &mut Context<C>) -> gpui::AnyElement {
        let t = wheel_gpui_core::markdown::inline(raw);
        let highlights: Vec<_> = t.runs.iter().map(|r| (r.range.clone(), inline_style(&r.mark))).collect();
        let text: gpui::SharedString = t.text.clone().into();
        let links: Vec<(Range<usize>, String)> = t.runs.iter().filter_map(|r| Some((r.range.clone(), r.mark.link.clone().filter(|l| has_scheme(l))?))).collect();
        if links.is_empty() {
            return self.words_as(n, "text", text, highlights, true, |styled| styled.into_any_element()).into_any_element();
        }
        let (ranges, dests): (Vec<_>, Vec<_>) = links.into_iter().unzip();
        let (view, pane) = (cx.weak_entity(), self.pane.to_owned());
        let id = el_id(self.pane, &n.id, "markdown");
        self.words_as(n, "text", text, highlights, true, |styled| gpui::InteractiveText::new(id, styled).on_click(ranges, move |i, window, cx| {
            let keys = window.modifiers();
            view.update(cx, |this, cx| { this.plugin_taken(&pane); this.plugin_open_link(&pane, &dests[i], keys, cx) }).ok();
        }).into_any_element()).into_any_element()
    }

    /// The component itself, inside its modifiers: `inner` is what its children inherit and
    /// `outer` where it sits.
    fn component(&self, n: &ViewNode, inner: Env, outer: Env, cx: &mut Context<C>) -> gpui::AnyElement {
        match n.component.as_str() {
            "Column" | "Row" => self.stack(n, inner, outer, cx),
            "Text" => {
                let raw = n.props.get("text").map(json_text).unwrap_or_default();
                if n.props.get("markdown").and_then(Json::as_bool) == Some(true) {
                    self.markdown_text(n, &raw, cx)
                } else {
                    self.words(n, "text", raw).into_any_element()
                }
            }
            "Divider" => {
                let line = div().bg(rgba(pane_color("separator").unwrap()));
                if n.string("axis") == Some("vertical") { line.w(px(1.)).h(px(18.)) } else { greedy(line.h(px(1.)), outer) }.into_any_element()
            }
            "Button" => self.button(n, inner, outer, cx),
            "TextField" => {
                let field = match self.host.fields.get(&n.id) {
                    Some((_, input, _)) => Input::new(input).appearance(false).p_0().into_any_element(),
                    None => div().into_any_element(),
                };
                // SwiftUI's macOS field: a rounded bezel on the text background, unless a `textFieldStyle` of `plain` drops it.
                // A press in the field gives it the keyboard, as a click into an NSTextField does.
                let key = crate::embeds::embed_key(self.pane, &n.id);
                let boxed = div().relative().child(field).child(recorded(self.pane, &format!("{}#field", n.id), self.controls)).capture_any_mouse_down(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    this.focus_pane(&key);
                    cx.notify();
                }));
                let boxed = if inner.plain_fields { boxed } else { boxed.px(px(5.)).py(px(3.)).rounded(px(5.)).bg(rgba(pane_color("textBackground").unwrap())).border_1().border_color(rgba(0xffffff26)) };
                // A longText is a TextEditor, which takes the height it is offered, as a `frame` minHeight.
                let boxed = if n.string("variant") == Some("longText") && !outer.in_row { boxed.flex_1() } else { boxed };
                greedy(boxed, outer).into_any_element()
            }
            "List" => self.list(n, inner, outer, cx),
            "Terminal" | "AgentChat" | "WebView" | "Map" | "Video" | "VideoStream" => C::draw_embed(self, n, outer, cx),
            "Icon" => {
                let name = symbol_name(n.string("name").unwrap_or(""));
                self.symbol(name, inner.size, inner.color >> 8).unwrap_or_else(|| self.warning_mark(n, "mark", n.string("name").unwrap_or("")).into_any_element())
            }
            "Image" => {
                // SwiftUI's Image: its own pixel size, or with `resizable` the size it is offered, which `aspectRatio`,
                // `scaledToFit` and `scaledToFill` shape and `frame` bounds.
                let Some(url) = n.string("url") else { return div().into_any_element() };
                let (src, natural, drawn): (gpui::ImageSource, _, _) = match page_file(url) {
                    None => (url.to_owned().into(), None, url.to_owned()),
                    // A file is on wheeld's machine, which may not be this one: wheeld sends its bytes.
                    Some((server, path)) => match self.images.page_on(&server, &path) {
                        crate::images::Load::Loaded { image, width, height, .. } => {
                            let drawn = image.id.to_string();
                            (crate::images::source(image), Some((width as f32, height as f32)), drawn)
                        }
                        crate::images::Load::Failed { error, .. } => return div().text_color(rgba(SECONDARY)).child(self.words(n, "error", format!("\u{1F5BC} {error}"))).into_any_element(),
                        crate::images::Load::Waiting => return div().into_any_element(),
                    },
                };
                // GPUI plays an animated picture only when it has an id, which names the picture too: its frame number must not outlive it.
                let playing = el_id(self.pane, &n.id, &format!("picture-{drawn}"));
                if !resizable(n) {
                    return gpui::img(src).id(playing).into_any_element();
                }
                // A web image's pixel size is known only once GPUI has loaded it: an img of its own size measures it.
                let natural = match natural {
                    Some(s) => Natural::Known(s),
                    None => Natural::Measure(gpui::img(src.clone()).into_any_element()),
                };
                // `<id>#image` records where the picture drew, for a check.
                let picture = div().size_full().relative().child(gpui::img(src).id(playing).object_fit(gpui::ObjectFit::Fill).size_full())
                    .child(recorded(self.pane, &format!("{}#image", n.id), self.controls));
                Proportioned { id: el_id(self.pane, &n.id, "image"), key: None, child: Some(picture.into_any_element()), natural, ratio: None, mode: ContentMode::Stretch, naturals: self.host.naturals.clone() }.into_any_element()
            }
            "Link" => {
                let Some(dest) = n.string("destination").filter(|d| has_scheme(d)) else { return div().into_any_element() };
                let title = n.string("title").unwrap_or(dest).to_owned();
                let (dest, pane) = (dest.to_owned(), self.pane.to_owned());
                div().id(el_id(self.pane, &n.id, "link")).cursor_pointer().text_color(rgb(ACCENT)).child(self.words(n, "title", title))
                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| { this.plugin_taken(&pane); this.plugin_open_link(&pane, &dest, e.modifiers(), cx) })).into_any_element()
            }
            "ProgressView" => {
                let title = n.string("title").unwrap_or("").to_owned();
                let mut col = div().flex().flex_col().gap(px(4.));
                match n.number("value") {
                    Some(v) => {
                        let total = n.number("total").unwrap_or(1.);
                        let frac = if total > 0. { (v / total).clamp(0., 1.) as f32 } else { 0. };
                        if !title.is_empty() {
                            col = col.child(self.words(n, "title", title.clone()));
                        }
                        let bar = div().h(px(6.)).rounded(px(3.)).bg(rgba(0xffffff1a)).child(div().h_full().rounded(px(3.)).bg(rgb(ACCENT)).w(gpui::relative(frac)));
                        greedy(col.child(bar), outer).into_any_element()
                    }
                    // hack: a still ring stands in for the spinning one until the cutover's motion pass (wheel-4d1o.7).
                    None => col.items_center().child(div().size(px(16.)).rounded_full().border_2().border_color(rgba(SECONDARY))).when(!title.is_empty(), |c| c.child(self.words(n, "title", title.clone()))).into_any_element(),
                }
            }
            // SwiftUI's `Spacer(minLength: 0)`: the room its stack has left, along the stack's own axis.
            "Spacer" => div().flex_1().min_w_0().min_h_0().into_any_element(),
            "Card" => {
                let first = n.parts().first().and_then(|id| self.tree.node(id));
                let mut card = div().p(px(10.)).rounded(px(6.)).bg(rgba(0xffffff0d)).border_1().border_color(rgba(0xffffff14));
                card = greedy(card, outer);
                if let Some(child) = first {
                    card = card.child(self.node(child, inner, cx));
                }
                card.into_any_element()
            }
            _ => self.control(n, inner, outer, cx).unwrap_or_else(|| if COMPONENTS.contains(&n.component.as_str()) { div().into_any_element() } else { self.warning_mark(n, "mark", &n.component).into_any_element() }),
        }
    }

    /// The red mark an unknown component, icon or modifier name draws, naming it.
    fn warning_mark(&self, n: &ViewNode, part: &str, name: &str) -> gpui::Div {
        div().text_size(px(10.)).text_color(rgba(pane_color("red").unwrap())).child(self.words(n, part, format!("⚠︎ {name}")))
    }

    fn stack(&self, n: &ViewNode, inner: Env, outer: Env, cx: &mut Context<C>) -> gpui::AnyElement {
        let row = n.component == "Row";
        let spacing = n.number("spacing").unwrap_or(8.) as f32;
        let justify = n.string("justify").unwrap_or("start");
        let align = n.string("align");
        let mut s = div().flex().gap(px(spacing));
        // A stack takes its content's height unless a child takes the height.
        if self.tree.takes_height(n) {
            s = tall(s, outer);
        }
        s = if row {
            match align { Some("start") => s.flex_row().items_start(), Some("end") => s.flex_row().items_end(), _ => s.flex_row().items_center() }
        } else {
            // A Column hugs its widest child unless a child takes the width, as a VStack does.
            let s = if takes_width(self.tree, n) { greedy(s.flex_col(), outer) } else { s.flex_col() };
            match align { Some("center") => s.items_center(), Some("end") => s.items_end(), _ => s.items_start() }
        };
        let spacer = || div().flex_1().min_w_0().min_h_0();
        let before = matches!(justify, "end" | "center" | "spaceEvenly" | "spaceAround");
        let between = matches!(justify, "spaceBetween" | "spaceEvenly" | "spaceAround");
        let after = row && matches!(justify, "start" | "center" | "spaceEvenly" | "spaceAround");
        let kids = self.kids(n.parts());
        // A Row holding a spacer takes the width it is offered (the spacer is greedy).
        if row && (before || after || between && kids.len() > 1) {
            s = greedy(s, outer);
        }
        // The gap goes between spacers too; SwiftUI's stack spacing does the same.
        if before && !kids.is_empty() {
            s = s.child(spacer());
        }
        for (i, k) in kids.iter().enumerate() {
            if i > 0 && between {
                s = s.child(spacer());
            }
            s = s.child(self.node(k, Env { in_row: row, ..inner }, cx));
        }
        // WheelUI's trailing spacer has `layoutPriority(-1)`: a child that takes the width leaves it none.
        if after && !kids.iter().any(|k| wide(self.tree, k)) {
            s = s.child(spacer());
        }
        s.into_any_element()
    }

    fn button(&self, n: &ViewNode, inner: Env, outer: Env, cx: &mut Context<C>) -> gpui::AnyElement {
        let label_node = n.parts().first().and_then(|id| self.tree.node(id));
        // A label that takes the width (an Image) gets it, as SwiftUI's Button sizes to its label.
        let wide_label = label_node.is_some_and(|k| wide(self.tree, k));
        let label = label_node.map(|k| self.node(k, Env { in_row: false, ..inner }, cx));
        let copied = self.host.copied.get(&n.id).is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(1500));
        let base = div().relative().flex().flex_row().items_center().justify_center();
        let mut b = if wide_label { greedy(base, outer) } else { base }.id(el_id(self.pane, &n.id, "button"));
        // SwiftUI's macOS default button, `keyboardShortcut(.defaultAction)`, draws in the accent as a primary one does.
        let variant = n.string("variant").or_else(|| crate::keys::is_default_button(n).then_some("primary"));
        b = match variant {
            Some("primary") => b.px(px(8.)).py(px(3.)).rounded(px(5.)).bg(inner.tint.map_or(rgb(ACCENT), rgba)).text_color(rgb(0xffffff)),
            Some("borderless") => b.text_color(rgb(ACCENT)),
            _ => b.px(px(8.)).py(px(3.)).rounded(px(5.)).bg(rgba(0xffffff2e)),
        };
        if let Some(label) = label {
            b = b.child(div().when(copied, |d| d.opacity(0.)).when(wide_label, |d| d.flex_1().min_w_0()).child(label));
        }
        if copied && let Some(check) = self.symbol("checkmark", inner.size, inner.color >> 8) {
            b = b.child(div().absolute().inset_0().flex().items_center().justify_center().child(check));
        }
        if inner.disabled {
            return b.opacity(0.4).into_any_element();
        }
        // `node_here` gives a borderless Button its click, on the box that holds its frame and padding.
        if variant == Some("borderless") {
            return b.into_any_element();
        }
        let (pane, id) = (self.pane.to_owned(), n.id.clone());
        b.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
            this.plugin_taken(&pane);
            this.plugin_press(&pane, &id, cx);
            cx.notify();
        })).into_any_element()
    }

    fn list(&self, n: &ViewNode, inner: Env, outer: Env, cx: &mut Context<C>) -> gpui::AnyElement {
        let horizontal = n.string("direction") == Some("horizontal");
        let spacing = n.number("spacing").unwrap_or(8.) as f32;
        let parts = n.parts();
        // `scrollTo` names a keyed child by its key, or a place among the parts from 1.
        let target = match n.props.get("scrollTo") {
            Some(Json::String(k)) => Some(child_id(&n.id, k)),
            Some(Json::Number(v)) => v.as_f64().and_then(|f| parts.get((f as usize).wrapping_sub(1))).map(|s| s.to_string()),
            _ => None,
        };
        if !horizontal {
            return self.lazy_list(n, &parts, target, spacing, inner, outer, cx);
        }
        let (handle, last) = self.host.scrolled.borrow().get(&n.id).cloned().unwrap_or_default();
        if target != last && let Some(ix) = target.as_ref().and_then(|t| parts.iter().position(|p| p == t)) {
            handle.scroll_to_top_of_item(ix);
        }
        let l = div().flex().gap(px(spacing));
        let l = if horizontal { greedy(l.flex_row().items_center(), outer) } else { tall(greedy(l.flex_col().items_start(), outer), outer) };
        let l = l.id(el_id(self.pane, &n.id, "list")).track_scroll(&handle);
        let mut l = if horizontal { l.overflow_x_scroll() } else { l.overflow_y_scroll() };
        // A scrolling row proposes no width, as SwiftUI's horizontal ScrollView: each part keeps its own and the row scrolls.
        for k in self.kids(parts) {
            l = l.child(div().flex().flex_none().child(self.node(k, Env { in_row: horizontal, ..inner }, cx)));
        }
        // The next draw scrolls only when `scrollTo` changes, and keeps what the person scrolled.
        self.host.scrolled.borrow_mut().insert(n.id.clone(), (handle, target));
        l.into_any_element()
    }

    /// A vertical List as GPUI's `list`: every row is built, but only the rows within `OVERDRAW` of
    /// its viewport lay out and paint, each kept at its last measured height while away, so a long
    /// feed costs what it shows. Rows keep their place by id across draws.
    #[allow(clippy::too_many_arguments)]
    fn lazy_list(&self, n: &ViewNode, parts: &[&str], target: Option<String>, spacing: f32, inner: Env, outer: Env, cx: &mut Context<C>) -> gpui::AnyElement {
        let ids: Vec<String> = self.kids(parts.iter().copied()).iter().map(|k| k.id.clone()).collect();
        let mut lists = self.host.lists.borrow_mut();
        let memo = lists.entry(n.id.clone()).or_insert_with(|| LazyList { state: gpui::ListState::new(0, gpui::ListAlignment::Top, px(OVERDRAW)), ids: vec![], target: None, spacing, env: inner, revision: None });
        if memo.sync(ids, (self.tree.revision(), self.images.settled())) {
            // A row's file images load as the list is drawn, not as the row nears the screen: a row
            // whose image came late would show a gap, then grow under the person's scroll.
            for id in &memo.ids {
                self.ask_images(id);
            }
        }
        (memo.spacing, memo.env) = (spacing, inner);
        if target != memo.target && let Some(ix) = target.as_ref().and_then(|t| memo.ids.iter().position(|id| id == t)) {
            memo.state.scroll_to(gpui::ListOffset { item_ix: ix, offset_in_item: px(0.) });
        }
        memo.target = target;
        // A row is built only when the list lays it out, so a page's cost follows what shows, not its length.
        let (pane, list) = (self.pane.to_owned(), n.id.clone());
        let l = gpui::list(memo.state.clone(), cx.processor(move |this: &mut C, ix: usize, _, cx| this.plugin_list_row(&pane, &list, ix, cx)));
        tall(greedy(div().flex().flex_col(), outer), outer).id(el_id(self.pane, &n.id, "list")).child(l.size_full()).into_any_element()
    }

    /// Queue the file image of every Image under node `id` for wheeld.
    fn ask_images(&self, id: &str) {
        let Some(n) = self.tree.node(id) else { return };
        if n.component == "Image" && let Some((server, path)) = n.string("url").and_then(page_file) {
            self.images.page_on(&server, &path);
        }
        for part in n.parts() {
            self.ask_images(part);
        }
    }

    /// Row `ix` of the lazy List `list`, as its last draw left the rows.
    pub fn list_row(&self, list: &str, ix: usize, cx: &mut Context<C>) -> gpui::AnyElement {
        let lists = self.host.lists.borrow();
        let Some(memo) = lists.get(list) else { return div().into_any_element() };
        let Some(k) = memo.ids.get(ix).and_then(|id| self.tree.node(id)) else { return div().into_any_element() };
        let (last, spacing, env) = (ix + 1 == memo.ids.len(), memo.spacing, memo.env);
        drop(lists);
        div().w_full().when(!last, |d| d.pb(px(spacing))).child(self.node(k, env, cx)).into_any_element()
    }

    /// `body` inside node `n`'s modifiers, in their order: the first is innermost. Also whether the
    /// result takes the width it is offered: each wrapper passes its content's greed on, and a
    /// frame sets its own.
    fn modify(&self, n: &ViewNode, body: gpui::AnyElement, env: Env, cx: &mut Context<C>) -> (gpui::AnyElement, bool, bool) {
        let mut el = body;
        let mut wide = takes_width(self.tree, n);
        let mut fills = self.tree.takes_height(n);
        // Every wrapper made here sits inside the node's own, a column, so it takes height down that column even in a Row.
        let within = Env { in_row: false, ..env };
        for (i, m) in n.modifiers().enumerate() {
            let Some((name, arg)) = m.iter().next() else { continue };
            let (inner_wide, inner_fills) = (wide, fills);
            // A container-relative length is fixed on each axis it names, as a frame's width or height.
            if let Some((h, v)) = m.get("containerRelativeFrame").and_then(relative_axes) {
                wide &= !h;
                fills &= !v;
            }
            if name == "safeAreaInset" {
                fills = true;
            }
            if name == "frame" && let Some(d) = arg.as_object() {
                if d.contains_key("width") {
                    wide = false;
                }
                if d.get("maxWidth").and_then(Json::as_str) == Some("infinity") {
                    wide = true;
                }
                // A height of its own stops the frame taking the height; maxHeight infinity takes it.
                if d.contains_key("height") || d.get("maxHeight").is_some_and(Json::is_number) {
                    fills = false;
                }
                if d.get("maxHeight").and_then(Json::as_str) == Some("infinity") {
                    fills = true;
                }
                // Content that already takes a column's width fills a frame that only takes the
                // width: its alignment has no room to act, so the wrapper is a layout node for nothing.
                if inner_wide && !env.in_row && d.get("maxWidth").and_then(Json::as_str) == Some("infinity") && d.keys().all(|k| k == "maxWidth" || k == "alignment") {
                    continue;
                }
            }
            // An `opacity`, `offset` or `frame` that an `animation` after it follows draws a tween between its values.
            let spec = matches!(name.as_str(), "opacity" | "offset" | "frame").then(|| n.modifiers().skip(i + 1).find_map(|m| m.get("animation").and_then(Json::as_object))).flatten();
            let (tweened, moving) = spec.map_or((None, false), |s| self.tween(&format!("{}#{i}", n.id), name.as_str(), arg, s));
            let arg = tweened.as_ref().unwrap_or(arg);
            el = match self.modifier(n, i, name, arg, el, within, inner_wide, inner_fills, cx) {
                Ok(e) => e,
                Err(e) => div().relative().when(wide, |d| greedy(d, within)).when(fills, |d| tall(d, within)).child(e).child(self.warning_mark(n, &format!("mark{i}"), name).absolute().top_0().right_0()).into_any_element(),
            };
            // A tween in progress asks for the next frame, which draws the next step of it.
            if moving {
                let probe = gpui::canvas(|_, _, _| (), |_, _, window, _| window.request_animation_frame()).absolute().top_0().left_0().size_full();
                el = div().relative().when(wide, |d| greedy(d, within)).when(fills, |d| tall(d, within)).child(el).child(probe).into_any_element();
            }
        }
        (el, wide, fills)
    }

    /// The tween of modifier `key`: `arg` with its numbers (an opacity, an offset's x and y, a frame's width and height) where
    /// the `animation` `spec` has them now, and whether it is still moving. The first draw, a change of shape and a change the
    /// animation's `value` did not come with all draw the target at once.
    fn tween(&self, key: &str, name: &str, arg: &Json, spec: &Map<String, Json>) -> (Option<Json>, bool) {
        let Some((shape, to)) = tween_numbers(name, arg) else { return (None, false) };
        let now = std::time::Instant::now();
        let value = spec.get("value").cloned().unwrap_or(Json::Null);
        let mut tweens = self.host.tweens.borrow_mut();
        let t = tweens.entry(key.to_owned()).or_insert_with(|| Tween::at_rest(&shape, &to, &value));
        let (shown, _) = t.value(now);
        if t.shape != shape {
            *t = Tween::at_rest(&shape, &to, &value);
        } else if t.value != value {
            let num = |k: &str, d: f64| spec.get(k).and_then(Json::as_f64).unwrap_or(d) as f32;
            *t = Tween { shape, from: shown, to, value, start: now, delay: num("delay", 0.), dur: num("duration", 0.35), curve: spec.get("curve").and_then(Json::as_str).unwrap_or("easeInOut").to_owned() };
        } else if t.to != to {
            *t = Tween::at_rest(&shape, &to, &value);
        }
        let (now_values, moving) = t.value(now);
        (Some(tween_arg(name, arg, &t.shape, &now_values)), moving)
    }

    /// One modifier around `el`; Err gives `el` back when the name or its argument is unknown.
    #[allow(clippy::too_many_arguments)]
    fn modifier(&self, n: &ViewNode, i: usize, name: &str, arg: &Json, el: gpui::AnyElement, env: Env, wide: bool, fills: bool, cx: &mut Context<C>) -> Result<gpui::AnyElement, gpui::AnyElement> {
        // A wrapper hugs its content, or takes the width (the height) when its content does.
        let wrap = || {
            let d = div().flex().flex_col().items_start();
            let d = if wide { greedy(d, Env { in_row: false, ..env }) } else { d };
            if fills { tall(d, env) } else { d }
        };
        let color = |a: &Json| a.as_str().and_then(pane_color);
        Ok(match name {
            "font" => match font_of(arg) {
                Some((size, w)) => {
                    let mut d = wrap().text_size(px(size)).font_weight(FontWeight(w));
                    if let Some(design) = arg.get("design").and_then(Json::as_str) {
                        d = match design { "monospaced" => d.font_family("Menlo"), "serif" => d.font_family("New York"), _ => d };
                    }
                    d.child(el).into_any_element()
                }
                None => return Err(el),
            },
            "fontWeight" => wrap().font_weight(weight(arg.as_str())).child(el).into_any_element(),
            "foregroundStyle" => match color(arg) { Some(c) => wrap().text_color(rgba(c)).child(el).into_any_element(), None => return Err(el) },
            "background" => match color(arg) {
                Some(c) => {
                    let mut d = wrap().bg(rgba(c));
                    if let Some([tl, tr, bl, br]) = rounding_after(n.modifiers().skip(i + 1)) {
                        d = d.rounded_tl(px(tl)).rounded_tr(px(tr)).rounded_bl(px(bl)).rounded_br(px(br));
                    }
                    d.child(el).into_any_element()
                }
                None => return Err(el),
            },
            "tint" => match color(arg) { Some(_) => el, None => return Err(el) },
            "textFieldStyle" => match arg.as_str() { Some("automatic" | "plain" | "roundedBorder") => el, _ => return Err(el) },
            "padding" => match padding(arg) {
                Some([t, r, b, l]) => wrap().pt(px(t)).pr(px(r)).pb(px(b)).pl(px(l)).child(el).into_any_element(),
                None => return Err(el),
            },
            "frame" => match arg.as_object() { Some(d) => frame(d, el, env, wide, fills), None => return Err(el) },
            "containerRelativeFrame" => match container_relative(arg) {
                Some(r) => {
                    let (cw, ch) = self.container_of(n);
                    let mut d = Map::new();
                    if r.horizontal {
                        d.insert("width".into(), Json::from(r.length(cw)));
                    }
                    if r.vertical {
                        d.insert("height".into(), Json::from(r.length(ch)));
                    }
                    d.insert("alignment".into(), Json::from(r.alignment));
                    frame(&d, el, env, wide && !r.horizontal, fills && !r.vertical)
                }
                None => return Err(el),
            },
            // A ViewThatFits' measuring pass is not where the view draws: it raises nothing.
            "onGeometryChange" if arg.is_object() && env.ideal => el,
            "onGeometryChange" if arg.is_object() => {
                let (pane, id, key, slot) = (self.pane.to_owned(), n.id.clone(), format!("modifiers.{i}.onGeometryChange"), format!("{}#{i}", n.id));
                let (seen, client) = (self.host.geometries.clone(), cx.entity().downgrade());
                wrap().relative().child(el).child(size_probe(move |size, cx| {
                    let size = (quarter(size.0), quarter(size.1));
                    if seen.borrow_mut().insert(slot.clone(), size) == Some(size) {
                        return;
                    }
                    // Raised once layout is done, as SwiftUI calls the action after the frame that changed the size.
                    let (pane, id, key, client) = (pane.clone(), id.clone(), key.clone(), client.clone());
                    cx.defer(move |cx| {
                        client.update(cx, |this, cx| {
                            this.plugin_raise(&pane, &id, &key, &serde_json::json!({"width": size.0, "height": size.1}), cx);
                            cx.notify();
                        }).ok();
                    });
                })).into_any_element()
            }
            // The Mac has no device safe area: the view fills what is left beside the pinned component, which takes the edge.
            "ignoresSafeArea" => match arg.get("edges") {
                Some(Json::String(e)) if safe_area_edge(e) => el,
                Some(Json::Array(list)) if !list.is_empty() && list.iter().all(|e| e.as_str().is_some_and(safe_area_edge)) => el,
                _ => return Err(el),
            },
            "safeAreaInset" => {
                let edge = arg.get("edge").and_then(Json::as_str).filter(|e| matches!(*e, "top" | "bottom" | "leading" | "trailing"));
                let bar = self.embedded(n, &format!("modifiers.{i}.safeAreaInset.content"));
                match (edge, bar) {
                    (Some(edge), Some(bar)) => {
                        let gap = px(arg.get("spacing").and_then(Json::as_f64).unwrap_or(0.) as f32);
                        let bar = div().flex_none().child(self.node(bar, Env { in_row: false, ..env }, cx));
                        let body = div().flex_1().min_w_0().min_h_0().child(el);
                        let d = if matches!(edge, "top" | "bottom") { div().flex().flex_col() } else { div().flex().flex_row() }.gap(gap);
                        let d = if matches!(edge, "top" | "leading") { d.child(bar).child(body) } else { d.child(body).child(bar) };
                        tall(greedy(d, Env { in_row: false, ..env }), env).into_any_element()
                    }
                    _ => return Err(el),
                }
            }
            "overlay" => match arg.get("stroke").and_then(color) {
                Some(c) => {
                    let r = arg.get("cornerRadius").and_then(Json::as_f64).unwrap_or(0.) as f32;
                    let w = arg.get("lineWidth").and_then(Json::as_f64).filter(|w| *w > 0.).unwrap_or(1.) as f32;
                    wrap().relative().child(el).child(div().absolute().inset_0().rounded(px(r)).border(px(w)).border_color(rgba(c))).into_any_element()
                }
                None => return Err(el),
            },
            "clipShape" => match (arg.get("cornerRadius").and_then(Json::as_f64), corner_radii(arg)) {
                (Some(r), _) => wrap().rounded(px(r as f32)).overflow_hidden().child(el).into_any_element(),
                (None, Some([tl, tr, bl, br])) => wrap().rounded_tl(px(tl)).rounded_tr(px(tr)).rounded_bl(px(bl)).rounded_br(px(br)).overflow_hidden().child(el).into_any_element(),
                (None, None) => return Err(el),
            },
            "controlSize" => el,
            "disabled" => if arg.as_bool() == Some(true) { wrap().opacity(0.4).child(el).into_any_element() } else { el },
            "opacity" => match arg.as_f64() { Some(o) => wrap().opacity(o as f32).child(el).into_any_element(), None => return Err(el) },
            "offset" => {
                let at = |k: &str| arg.get(k).and_then(Json::as_f64).unwrap_or(0.) as f32;
                wrap().relative().left(px(at("x"))).top(px(at("y"))).child(el).into_any_element()
            }
            // The Image drew itself resizable (`resizable`); on any other view SwiftUI has no such modifier.
            "resizable" => match arg.as_bool() { Some(true) if n.component == "Image" => el, _ => return Err(el) },
            "scaledToFit" | "scaledToFill" => match arg.as_bool() {
                Some(true) => self.proportioned(n, i, el, None, if name == "scaledToFit" { ContentMode::Fit } else { ContentMode::Fill }, wide, fills),
                _ => return Err(el),
            },
            "aspectRatio" => match aspect_ratio(arg) { Some((ratio, mode)) => self.proportioned(n, i, el, ratio, mode, wide, fills), None => return Err(el) },
            "onTapGesture" => match tap_count(arg, "action") {
                Some(count) => self.tap(n, i, count, tap_counts(n), format!("modifiers.{i}.onTapGesture.action"), false, wrap(), el, cx),
                None => return Err(el),
            },
            // The page's own right-click menu (GPUI's Mac window sends a control-click as a right click). The innermost view with one wins.
            "contextMenu" if arg.is_array() => {
                let (pane, id) = (self.pane.to_owned(), n.id.clone());
                wrap().relative().id(el_id(self.pane, &n.id, &format!("menu{i}"))).child(el)
                    .child(recorded(self.pane, &format!("{}#menu{i}", n.id), self.controls))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        if this.plugin_context_menu(&pane, &id, i, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .into_any_element()
            }
            // SwiftUI's three ways to attach a gesture. A control inside keeps its own press and drag under `gesture`,
            // as SwiftUI's child gesture wins there; the other two take the press as well.
            "gesture" | "simultaneousGesture" | "highPriorityGesture" => match gesture_of(arg) {
                Some(("SpatialTapGesture", g)) => match tap_count(g, "onEnded") {
                    Some(count) => self.tap(n, i, count, tap_counts(n), format!("modifiers.{i}.{name}.SpatialTapGesture.onEnded"), true, wrap(), el, cx),
                    None => return Err(el),
                },
                Some(("DragGesture", g)) if has_closure(g, &["onChanged", "onEnded"]) => self.drag(n, i, name, g, wrap(), el, cx),
                Some(("LongPressGesture", g)) if has_closure(g, &["onEnded"]) => self.long_press(n, i, name, g, wrap(), el, cx),
                Some(("MagnifyGesture", g)) if has_closure(g, &["onChanged", "onEnded"]) => self.magnify(n, i, name, g, wrap(), el, cx),
                // The Mac has no rotation event to hear (gpui reports pinches, not rotations), so a RotateGesture draws and never fires.
                Some(("RotateGesture", g)) if has_closure(g, &["onChanged", "onEnded"]) => el,
                _ => return Err(el),
            },
            // One accessibility node per view for its label and traits, placed where the first of them stands.
            "accessibilityLabel" | "accessibilityAddTraits" => {
                let valid = if name == "accessibilityLabel" { arg.is_string() } else { a11y_traits(arg).is_some() };
                if !valid {
                    return Err(el);
                }
                let valid_here = |m: &serde_json::Map<String, Json>| m.get("accessibilityLabel").is_some_and(Json::is_string) || m.get("accessibilityAddTraits").is_some_and(|t| a11y_traits(t).is_some());
                if n.modifiers().position(valid_here) == Some(i) {
                    self.accessible(n, i, wrap(), el)
                } else {
                    el
                }
            }
            "focusable" => match arg.as_bool() {
                Some(true) => self.focusable(n, i, wrap(), el, cx),
                Some(false) => el,
                None => return Err(el),
            },
            // Its value and action are the pane's to act on (`Client::sync_plugin_focus`); it draws nothing.
            "focused" if arg.is_object() => el,
            // Keys are the pane's to route (`Client::plugin_key`); these draw nothing.
            "onKeyPress" if crate::keys::KeyPress::parse(arg).is_some() => el,
            "onExitCommand" if arg.is_object() => el,
            "keyboardShortcut" if crate::keys::Shortcut::parse(arg).is_some() => {
                // A ViewThatFits' measuring pass is not where the view draws.
                if !env.ideal {
                    self.host.shortcuts.borrow_mut().insert(n.id.clone());
                }
                el
            }
            "lineLimit" => match arg.as_f64().filter(|f| *f >= 1.) { Some(l) => wrap().line_clamp(l as usize).text_ellipsis().child(el).into_any_element(), None => return Err(el) },
            "truncationMode" => {
                let d = wrap().min_w_0().overflow_hidden().whitespace_nowrap();
                match arg.as_str() {
                    Some("head") => d.text_ellipsis_start().child(el).into_any_element(),
                    Some("middle") => d.text_ellipsis_middle().child(el).into_any_element(),
                    Some("tail") => d.text_ellipsis().child(el).into_any_element(),
                    _ => return Err(el),
                }
            }
            "fixedSize" => wrap().flex_none().whitespace_nowrap().child(el).into_any_element(),
            "help" => match arg.as_str() {
                Some(t) => wrap().id(el_id(self.pane, &n.id, &format!("help{i}"))).child(el).tooltip(crate::tooltip::tip(t)).into_any_element(),
                None => return Err(el),
            },
            // A node that can be picked up and dropped on a `dropDestination {for = "payload"}`: `payload` is what the target's action gets.
            // The drag image is a chip with the text lines inside `preview` (a stack, its text and nothing of its layout), else `payload.label`.
            "draggable" if arg.is_object() => {
                let payload = Payload { value: arg.get("payload").cloned().unwrap_or(Json::Null), label: arg.get("payload").and_then(|p| p.get("label")).and_then(Json::as_str).unwrap_or("").to_owned() };
                let lines = self.embedded(n, &format!("modifiers.{i}.draggable.preview")).map(|p| preview_lines(self.tree, p)).unwrap_or_default();
                wrap().id(el_id(self.pane, &n.id, &format!("drag{i}"))).on_drag(payload, move |p, _, _, cx| {
                    let lines = if lines.is_empty() && !p.label.is_empty() { vec![p.label.clone()] } else { lines.clone() };
                    cx.new(|_| Ghost(lines))
                }).child(el).into_any_element()
            }
            // A payload dragged over the view raises `isTargeted` with `targeted`; dropped on it, `action` gets `payload`, `x` and `y` in the view's points.
            "dropDestination" if arg.get("for").and_then(Json::as_str) == Some("payload") => {
                let (pane, id, base) = (self.pane.to_owned(), n.id.clone(), format!("modifiers.{i}.dropDestination"));
                let spot = format!("{}#drop{i}", n.id);
                let (moved, dropped) = ((pane.clone(), id.clone(), base.clone()), (pane.clone(), id.clone(), base, spot.clone()));
                wrap().relative().id(el_id(self.pane, &n.id, &format!("drop{i}")))
                    .on_drag_move::<Payload>(cx.listener(move |this, e: &gpui::DragMoveEvent<Payload>, _, cx| {
                        let (pane, id, base) = &moved;
                        let inside = e.bounds.contains(&e.event.position);
                        let at = (e.event.position.x - e.bounds.origin.x, e.event.position.y - e.bounds.origin.y);
                        let Some(host) = this.plugins().get(pane) else { return };
                        let entered = if inside { host.targeted.borrow_mut().insert(id.clone()) } else { host.targeted.borrow_mut().remove(id) };
                        // While over the view the place is raised as it changes, so a page can draw where the drop would land.
                        let place = (f32::from(at.0).round(), f32::from(at.1).round());
                        let moved = inside && host.over.borrow_mut().insert(id.clone(), place) != Some(place);
                        if !inside {
                            host.over.borrow_mut().remove(id);
                        }
                        if entered || moved {
                            let mut event = serde_json::json!({"targeted": inside});
                            if inside {
                                event["x"] = place.0.into();
                                event["y"] = place.1.into();
                                event["payload"] = e.drag(cx).value.clone();
                            }
                            this.plugin_raise(pane, id, &format!("{base}.isTargeted"), &event, cx);
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, p: &Payload, window, cx| {
                        let (pane, id, base, spot) = &dropped;
                        let at = this.controls().borrow().iter().rev().find(|c| c.agent == *pane && c.id == *spot).map_or(gpui::point(px(0.), px(0.)), |c| c.bounds.origin);
                        let m = window.mouse_position();
                        if let Some(h) = this.plugins().get(pane) {
                            h.over.borrow_mut().remove(id);
                        }
                        if this.plugins().get(pane).is_some_and(|h| h.targeted.borrow_mut().remove(id)) {
                            this.plugin_raise(pane, id, &format!("{base}.isTargeted"), &serde_json::json!({"targeted": false}), cx);
                        }
                        let context = serde_json::json!({"payload": p.value, "x": f32::from(m.x - at.x), "y": f32::from(m.y - at.y)});
                        this.plugin_raise(pane, id, &format!("{base}.action"), &context, cx);
                        cx.notify();
                    }))
                    .child(el)
                    .child(crate::scoped::recorded(self.pane, &spot, self.controls))
                    .into_any_element()
            }
            // Files from Finder dropped on the view; `for` is `"files"`, the one kind a drop takes.
            "dropDestination" if arg.get("for").and_then(Json::as_str) == Some("files") => {
                let (pane, id) = (self.pane.to_owned(), n.id.clone());
                C::plugin_drop_target(&pane, &id, i, wrap(), el, cx)
            }
            // The picker opens on the draw that first reads `presented` true; the script puts it back to false from the action.
            "fileImporter" if arg.is_object() => {
                let (pane, id) = (self.pane.to_owned(), n.id.clone());
                if arg.get("presented").and_then(Json::as_bool) == Some(true) {
                    if self.host.importing.borrow_mut().insert(id.clone()) {
                        let (key, multiple) = (format!("modifiers.{i}.fileImporter.action"), arg.get("allowsMultipleSelection").and_then(Json::as_bool) == Some(true));
                        let types = picker_types(arg.get("allowedContentTypes"));
                        let client = cx.entity().downgrade();
                        cx.defer(move |cx| {
                            client.update(cx, |this, cx| this.plugin_pick_files(&pane, &id, &key, multiple, types, cx)).ok();
                        });
                    }
                } else {
                    self.host.importing.borrow_mut().remove(&id);
                }
                el
            }
            "onHover" if arg.is_object() => {
                let (pane, id, key) = (self.pane.to_owned(), n.id.clone(), format!("modifiers.{i}.onHover"));
                wrap().id(el_id(self.pane, &n.id, &format!("onhover{i}"))).child(el).on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    this.plugin_raise(&pane, &id, &key, &serde_json::json!({"hovering": over}), cx);
                    cx.notify();
                })).into_any_element()
            }
            "hoverEffect" => match arg.as_str() {
                Some("none") => el,
                Some("highlight") => self.highlight(n, &format!("hl{i}"), wrap(), env.disabled, cx).child(el).into_any_element(),
                _ => return Err(el),
            },
            // zoomIn and zoomOut ride on the two cursor styles Wheel draws nowhere else (`DragCopy`, `DragLink`), which the
            // gpui_macos on the zed mirror's `wheel` branch draws as AppKit's zoom cursors: gpui's own enum has none.
            "pointerStyle" => {
                let style = match arg.as_str() {
                    Some("link") => gpui::CursorStyle::PointingHand,
                    Some("grabIdle") => gpui::CursorStyle::OpenHand,
                    Some("grabActive") => gpui::CursorStyle::ClosedHand,
                    Some("zoomIn") => gpui::CursorStyle::DragCopy,
                    Some("zoomOut") => gpui::CursorStyle::DragLink,
                    Some("columnResize") => gpui::CursorStyle::ResizeLeftRight,
                    Some("rowResize") => gpui::CursorStyle::ResizeUpDown,
                    Some("frameResize") => gpui::CursorStyle::ResizeUpLeftDownRight,
                    _ => return Err(el),
                };
                wrap().id(el_id(self.pane, &n.id, &format!("ptr{i}"))).cursor(style).child(el).into_any_element()
            }
            // What SwiftUI applies to text inside that this slice draws as it is; none marks.
            "multilineTextAlignment" => match arg.as_str() {
                Some("leading") => wrap().text_left().child(el).into_any_element(),
                Some("center") => wrap().text_center().child(el).into_any_element(),
                Some("trailing") => wrap().text_right().child(el).into_any_element(),
                _ => return Err(el),
            },
            "monospacedDigit" | "textCase" | "textSelection" | "tracking" | "layoutPriority" | "animation" => el,
            _ => return Err(el),
        })
    }

    /// Modifier `i` of node `n`, an `aspectRatio` of `ratio` (None: its content's own) in `mode`, around `el`, whose
    /// content takes the width (`wide`) and the height (`fills`) it is offered or not. SwiftUI proposes the shaped size
    /// and the content answers it: content that takes the offer (a resizable Image, a frame of infinity) becomes that
    /// size, and content with a size of its own keeps it, so it is drawn as it is. A resizable Image's own size is its
    /// pixels' when only `resizable` comes before; any other content's is measured.
    #[allow(clippy::too_many_arguments)]
    fn proportioned(&self, n: &ViewNode, i: usize, el: gpui::AnyElement, ratio: Option<f32>, mode: ContentMode, wide: bool, fills: bool) -> gpui::AnyElement {
        let own = n.component == "Image" && resizable(n) && n.modifiers().take(i).all(|m| m.contains_key("resizable"));
        if !own && !(wide && fills) {
            return el;
        }
        let pixels = || match page_file(n.string("url")?).map(|(server, path)| self.images.page_on(&server, &path))? {
            crate::images::Load::Loaded { width, height, .. } => Some((width as f32, height as f32)),
            _ => None,
        };
        let natural = own.then(pixels).flatten().map_or(Natural::Child, Natural::Known);
        // A column as large as the size chosen, so content that takes the offer (a frame of infinity) fills it and the
        // rest sits in its centre; with nothing proposed it hugs the content, which is the size measured.
        let child = div().size_full().flex().flex_col().items_center().justify_center().child(el).into_any_element();
        Proportioned { id: el_id(self.pane, &n.id, &format!("ratio{i}")), key: Some(format!("{}#{i}", n.id)), child: Some(child), natural, ratio, mode, naturals: self.host.naturals.clone() }.into_any_element()
    }

    /// The size of the container node `n`'s `containerRelativeFrame` measures, as SwiftUI finds it, on each axis: the
    /// nearest container around it that bounds that axis (`container_axes`), as it last drew, else the pane's visible
    /// page. A sheet or popover is the container of what it holds, sized by the rest of its content: until it has drawn,
    /// the view takes nothing, and the sheet then measures what is left and the view takes its share of that.
    fn container_of(&self, n: &ViewNode) -> (f32, f32) {
        let (mut w, mut h) = (None, None);
        let sizes = self.host.containers.borrow();
        for a in ancestors(&n.id) {
            let Some(k) = self.tree.node(a) else { continue };
            // What the sheet or popover holds, not its trigger or label, which the page around draws.
            let held = |parts: &[&str]| parts.iter().any(|p| crate::host::inside(&n.id, p));
            let parts = k.parts();
            if matches!(k.component.as_str(), "Modal" | "Popover") && self.host.open.contains(a) && held(parts.get(1..).unwrap_or_default())
                || k.component == "Modal" && k.bool("presented") == Some(true) && held(&parts) {
                let (cw, ch) = sizes.get(a).copied().unwrap_or((0., 0.));
                w = w.or(Some(cw));
                h = h.or(Some(ch));
            } else if let Some(&(cw, ch)) = sizes.get(a) {
                let (bw, bh) = container_axes(self.tree, k);
                w = w.or(bw.then_some(cw));
                h = h.or(bh.then_some(ch));
            }
            if w.is_some() && h.is_some() {
                break;
            }
        }
        (w.unwrap_or(self.width), h.unwrap_or(self.host.viewport.get()))
    }

    /// For a container node `n` (`container_axes`) drawn in `env`, when a view in the tree has a `containerRelativeFrame`, a probe that
    /// keeps its drawn size in the host's `containers` and draws the page again when it changes, so the views sized
    /// against it follow.
    fn container_probe(&self, n: &ViewNode, env: Env, cx: &mut Context<C>) -> Option<impl IntoElement> {
        // A ViewThatFits' measuring pass lays a container out at its content's size, which a view in it would follow.
        if env.ideal || container_axes(self.tree, n) == (false, false) {
            return None;
        }
        self.measure(&n.id, cx)
    }

    /// A probe filling its `relative` parent that keeps the size it draws at as node `id`'s container size, when a view in
    /// the tree has a `containerRelativeFrame`. A sheet or popover keeps at least SwiftUI's smallest, 100 points, so a
    /// sheet holding only views sized against it does not shrink to nothing.
    pub fn measure(&self, id: &str, cx: &mut Context<C>) -> Option<impl IntoElement> {
        if !self.tree.all().any(|k| k.modifiers().any(|m| m.contains_key("containerRelativeFrame"))) {
            return None;
        }
        let floor = if self.tree.node(id).is_some_and(|n| matches!(n.component.as_str(), "Modal" | "Popover")) { 100. } else { 0. };
        let (seen, id, pane, client) = (self.host.containers.clone(), id.to_owned(), self.pane.to_owned(), cx.entity().downgrade());
        Some(size_probe(move |size, cx| {
            let mut size = (size.0.max(floor), size.1);
            // A sheet or popover is measured with its views that are sized against it still empty; they then widen it,
            // so what it grows to is not taken for what it is, and the size stays until the sheet closes.
            if floor > 0. && let Some(&(w, h)) = seen.borrow().get(&id) {
                size = (size.0.min(w), size.1.min(h));
            }
            if seen.borrow_mut().insert(id, size) == Some(size) {
                return;
            }
            // `get_mut` marks the cached page, and the notify draws it.
            cx.defer(move |cx| {
                client.update(cx, |this, cx| {
                    this.plugins_mut().get_mut(&pane);
                    cx.notify();
                }).ok();
            });
        }))
    }

    /// Modifier `i` of node `n`, `focusable = true`, around `el` in wrapper `d`, as SwiftUI's `focusable()`: a click
    /// gives the view the keyboard inside its pane, and while the pane holds the keyboard the view that has it
    /// draws the system focus ring. `<id>#focus` records where it drew, for a check's click.
    fn focusable(&self, n: &ViewNode, i: usize, d: gpui::Div, el: gpui::AnyElement, cx: &mut Context<C>) -> gpui::AnyElement {
        let held = self.host.keyboard.get() && self.host.focused_embed.as_deref() == Some(n.id.as_str());
        let key = crate::embeds::embed_key(self.pane, &n.id);
        let d = d.relative().id(el_id(self.pane, &n.id, &format!("focus{i}"))).child(el)
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                // The pane's own press, next, leaves the view the keyboard (`Client::focus_pane`).
                this.focus_pane(&key);
                cx.notify();
            }));
        // NSColor.keyboardFocusIndicatorColor: the accent at half opacity, 3 pt outside the view.
        let d = if held { d.child(div().absolute().inset(px(-3.)).rounded(px(5.)).border(px(3.)).border_color(rgba((ACCENT << 8) | 0x80))) } else { d };
        d.child(recorded(self.pane, &format!("{}#focus", n.id), self.controls)).into_any_element()
    }

    /// Node `n`'s accessibility node, around `el` in wrapper `d`: the last `accessibilityLabel` as its label and the
    /// `accessibilityAddTraits` together as its role (and selected state), as VoiceOver reads a SwiftUI view.
    fn accessible(&self, n: &ViewNode, i: usize, d: gpui::Div, el: gpui::AnyElement) -> gpui::AnyElement {
        let label = n.modifiers().filter_map(|m| m.get("accessibilityLabel").and_then(Json::as_str)).last().map(str::to_owned);
        let traits: Vec<&str> = n.modifiers().filter_map(|m| m.get("accessibilityAddTraits")).filter_map(a11y_traits).flatten().collect();
        let mut d = d.id(el_id(self.pane, &n.id, &format!("a11y{i}")));
        // Every node reported needs a role; a label on a view with none is a group.
        // A control keeps the role it has under a label alone, as SwiftUI's accessibilityLabel leaves its traits.
        let own = match n.component.as_str() {
            "Button" => Some(gpui::Role::Button),
            "Link" => Some(gpui::Role::Link),
            "Toggle" => Some(gpui::Role::Switch),
            "TextField" => Some(gpui::Role::TextInput),
            "Image" | "Icon" => Some(gpui::Role::Image),
            _ => None,
        };
        d = d.role(a11y_role(&traits).or(own).unwrap_or(gpui::Role::Group));
        if let Some(label) = label {
            d = d.aria_label(label);
        }
        if traits.contains(&"isSelected") {
            d = d.aria_selected(true);
        }
        d.child(el).into_any_element()
    }

    /// Modifier `i` of node `n`, a tap of `count` clicks around `el` in wrapper `d`, as SwiftUI's `onTapGesture(count:)`
    /// and `SpatialTapGesture(count:)`: the click that completes the count, as the system's double-click interval
    /// counts clicks, raises `key`, with `{x, y}`, where it landed in the view's own points, when `spatial`. A control
    /// inside keeps its own click, as SwiftUI's does. A click that also completes a tap of a larger count on the same
    /// view (`all` holds every count it has) belongs to that one alone. `<id>#tap<i>` records where it drew, for a check's click.
    #[allow(clippy::too_many_arguments)]
    fn tap(&self, n: &ViewNode, i: usize, count: usize, all: Vec<usize>, key: String, spatial: bool, d: gpui::Div, el: gpui::AnyElement, cx: &mut Context<C>) -> gpui::AnyElement {
        let origin = Rc::new(std::cell::Cell::new(gpui::Point::<Pixels>::default()));
        let drawn = origin.clone();
        let (pane, id) = (self.pane.to_owned(), n.id.clone());
        let press = pane.clone();
        d.relative().id(el_id(self.pane, &n.id, &format!("tap{i}"))).child(el)
            .child(gpui::canvas(move |b, _, _| drawn.set(b.origin), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .child(recorded(self.pane, &format!("{}#tap{i}", n.id), self.controls))
            // A control inside marks the click it takes (`plugin_taken`) on its way up; each press starts unmarked.
            .capture_any_mouse_down(cx.listener(move |this, _: &MouseDownEvent, _, _| this.plugin_untaken(&press)))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                if this.plugin_taken_by_control(&pane) || !taps(e.click_count(), count) || all.iter().any(|a| *a > count && taps(e.click_count(), *a)) {
                    return;
                }
                let at = e.position() - origin.get();
                let context = if spatial { serde_json::json!({"x": f32::from(at.x), "y": f32::from(at.y)}) } else { serde_json::json!({}) };
                this.plugin_raise(&pane, &id, &key, &context, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    /// Modifier `i` (`name`: gesture, simultaneousGesture or highPriorityGesture) of node `n`, a `DragGesture` around
    /// `el` in wrapper `d`, as SwiftUI's: past `minimumDistance` (10 pt when absent) each move raises `onChanged` and the
    /// release raises `onEnded`, both with `location`, `startLocation`, `translation` and `velocity`. It moves nothing:
    /// the script moves the view by its own modifiers. A press that never passes the distance raises nothing. Moves and
    /// the release are heard from the window, so the drag goes on where the pointer leaves the view, as SwiftUI's does.
    #[allow(clippy::too_many_arguments)]
    fn drag(&self, n: &ViewNode, i: usize, name: &str, spec: &Json, d: gpui::Div, el: gpui::AnyElement, cx: &mut Context<C>) -> gpui::AnyElement {
        let min = spec.get("minimumDistance").and_then(Json::as_f64).filter(|m| *m >= 0.).unwrap_or(f64::from(DRAG_START)) as f32;
        let has = |c: &str| spec.get(c).is_some_and(Json::is_object);
        let (changed, ended) = (has("onChanged"), has("onEnded"));
        let base = format!("modifiers.{i}.{name}.DragGesture");
        let (pane, id, key) = (self.pane.to_owned(), n.id.clone(), format!("{}#{i}", n.id));
        let origin = Rc::new(std::cell::Cell::new(gpui::Point::<Pixels>::default()));
        let (drawn, me) = (origin.clone(), cx.entity());
        let press = (pane.clone(), key.clone(), origin.clone(), self.pane.to_owned());
        let listen = (pane, id, key, origin, base, min);
        d.relative().id(el_id(self.pane, &n.id, &format!("drag{i}"))).child(el)
            .child(gpui::canvas(move |b, _, _| drawn.set(b.origin), move |_, _, window, _| {
                let (pane, id, key, origin, base, min) = listen.clone();
                let (moves, ups) = (me.clone(), me.clone());
                let (pane_up, id_up, key_up, origin_up, base_up) = (pane.clone(), id.clone(), key.clone(), origin.clone(), base.clone());
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Bubble || e.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    moves.update(cx, |this, cx| {
                        let value = {
                            let Some(host) = this.plugins().get(&pane) else { return };
                            let mut presses = host.presses.borrow_mut();
                            let Some(p) = presses.get_mut(&key) else { return };
                            let Some(from) = p.from else { return };
                            if !p.began && !drag_started(e.position - from, min) {
                                return;
                            }
                            p.began = true;
                            let now = std::time::Instant::now();
                            p.track(e.position, now);
                            p.value(from, e.position, origin.get(), now)
                        };
                        if changed {
                            this.plugin_raise(&pane, &id, &format!("{base}.onChanged"), &value, cx);
                            cx.notify();
                        }
                    });
                });
                // Before the children: a release that ends a drag is not also a click on what lies under the pointer.
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Capture || e.button != MouseButton::Left {
                        return;
                    }
                    let began = ups.update(cx, |this, cx| {
                        let value = {
                            let Some(host) = this.plugins().get(&pane_up) else { return false };
                            let mut presses = host.presses.borrow_mut();
                            let Some(p) = presses.get_mut(&key_up) else { return false };
                            let Some(from) = p.from.take() else { return false };
                            if !std::mem::take(&mut p.began) {
                                return false;
                            }
                            p.value(from, e.position, origin_up.get(), std::time::Instant::now())
                        };
                        if ended {
                            this.plugin_raise(&pane_up, &id_up, &format!("{base_up}.onEnded"), &value, cx);
                            cx.notify();
                        }
                        true
                    });
                    if began {
                        cx.stop_propagation();
                    }
                });
            }).absolute().top_0().left_0().size_full())
            .child(recorded(self.pane, &format!("{}#drag{i}", n.id), self.controls))
            // The press that reaches the outermost gesture view first is unclaimed; the innermost `gesture` then takes
            // it alone, as SwiftUI gives a press to the child's gesture, while the other two kinds take it as well.
            .capture_any_mouse_down(cx.listener({
                let pane = self.pane.to_owned();
                move |this, _: &MouseDownEvent, _, _| {
                    if let Some(h) = this.plugins().get(&pane) {
                        h.claimed.set(false);
                    }
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener({
                let child_first = name == "gesture";
                move |this, e: &MouseDownEvent, _, _| {
                    let Some(host) = this.plugins().get(&press.0) else { return };
                    if child_first && host.claimed.replace(true) {
                        return;
                    }
                    host.presses.borrow_mut().insert(press.1.clone(), Press::down(e.position, press.2.get()));
                }
            }))
            .into_any_element()
    }

    /// Modifier `i` of node `n`, a `MagnifyGesture` around `el` in wrapper `d`, as SwiftUI's: a pinch that begins over the
    /// view raises `onChanged` with each step and `onEnded` when it ends, with `magnification` (the scale since the pinch
    /// began, 1 at the start) and `startLocation` in the view's own points. It scales nothing: the script does, by its own
    /// modifiers. Pinch steps are heard from the window, so a pinch goes on when the script shrinks the view from under
    /// the pointer.
    #[allow(clippy::too_many_arguments)]
    fn magnify(&self, n: &ViewNode, i: usize, name: &str, spec: &Json, d: gpui::Div, el: gpui::AnyElement, cx: &mut Context<C>) -> gpui::AnyElement {
        let has = |c: &str| spec.get(c).is_some_and(Json::is_object);
        let (changed, ended) = (has("onChanged"), has("onEnded"));
        let base = format!("modifiers.{i}.{name}.MagnifyGesture");
        let (pane, id, key, me) = (self.pane.to_owned(), n.id.clone(), format!("{}#{i}", n.id), cx.entity());
        d.relative().id(el_id(self.pane, &n.id, &format!("magnify{i}")))
            .child(el)
            .child(gpui::canvas(|_, _, _| {}, move |bounds, _, window, _| {
                let (pane, id, key, me, base) = (pane.clone(), id.clone(), key.clone(), me.clone(), base.clone());
                window.on_mouse_event(move |e: &gpui::PinchEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Bubble {
                        return;
                    }
                    me.update(cx, |this, cx| {
                        let Some(host) = this.plugins().get(&pane) else { return };
                        let (value, last) = {
                            let mut pinches = host.pinches.borrow_mut();
                            let started = matches!(e.phase, gpui::TouchPhase::Started);
                            // A pinch belongs to the view it began over; one that began elsewhere is not this view's.
                            if !pinches.contains_key(&key) && !(started && bounds.contains(&e.position)) {
                                return;
                            }
                            let (was, start) = if started { (1., (f32::from((e.position - bounds.origin).x), f32::from((e.position - bounds.origin).y))) } else { pinches.get(&key).copied().unwrap_or((1., (0., 0.))) };
                            let now = magnified(was, e.delta);
                            let last = matches!(e.phase, gpui::TouchPhase::Ended);
                            if last { pinches.remove(&key); } else { pinches.insert(key.clone(), (now, start)); }
                            (serde_json::json!({"magnification": now, "startLocation": {"x": start.0, "y": start.1}}), last)
                        };
                        if (last && ended) || (!last && changed) {
                            this.plugin_raise(&pane, &id, &format!("{base}.{}", if last { "onEnded" } else { "onChanged" }), &value, cx);
                        }
                        cx.notify();
                    });
                });
            }).absolute().top_0().left_0().size_full())
            .child(recorded(self.pane, &format!("{}#magnify{i}", n.id), self.controls))
            .into_any_element()
    }

    /// Modifier `i` of node `n`, a `LongPressGesture` around `el` in wrapper `d`, as SwiftUI's: a press held
    /// `minimumDuration` seconds (0.5 when absent) without moving past `maximumDistance` points (10 when absent)
    /// raises `onEnded`, at the moment the duration is up, while the button is still down. A move past the distance
    /// anywhere in the window, or the release, ends the press.
    #[allow(clippy::too_many_arguments)]
    fn long_press(&self, n: &ViewNode, i: usize, name: &str, spec: &Json, d: gpui::Div, el: gpui::AnyElement, cx: &mut Context<C>) -> gpui::AnyElement {
        let secs = spec.get("minimumDuration").and_then(Json::as_f64).filter(|m| *m >= 0.).unwrap_or(0.5);
        let reach = spec.get("maximumDistance").and_then(Json::as_f64).filter(|m| *m >= 0.).unwrap_or(10.) as f32;
        let raised = format!("modifiers.{i}.{name}.LongPressGesture.onEnded");
        let (pane, id, key) = (self.pane.to_owned(), n.id.clone(), format!("{}#{i}", n.id));
        let me = cx.entity();
        let press = (pane.clone(), id, key.clone());
        let listen = (pane, key);
        d.relative().id(el_id(self.pane, &n.id, &format!("press{i}"))).child(el)
            .child(gpui::canvas(|_, _, _| {}, move |_, _, window, _| {
                let (pane, key) = listen.clone();
                let (moves, ups) = (me.clone(), me.clone());
                let (pane_up, key_up) = (pane.clone(), key.clone());
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Bubble || e.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    moves.update(cx, |this, _| {
                        let Some(host) = this.plugins().get(&pane) else { return };
                        if let Some(p) = host.presses.borrow_mut().get_mut(&key) && let Some(from) = p.from && drag_started(e.position - from, reach.max(f32::MIN_POSITIVE)) {
                            p.from = None;
                        }
                    });
                });
                // Capture: a release that ends a text selection never bubbles.
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Capture && e.button == MouseButton::Left {
                        ups.update(cx, |this, _| {
                            if let Some(h) = this.plugins().get(&pane_up) {
                                h.presses.borrow_mut().remove(&key_up);
                            }
                        });
                    }
                });
            }).absolute().top_0().left_0().size_full())
            .child(recorded(self.pane, &format!("{}#press{i}", n.id), self.controls))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                let token = PRESS_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let (pane, id, key) = press.clone();
                let Some(host) = this.plugins().get(&pane) else { return };
                host.presses.borrow_mut().insert(key.clone(), Press { token, ..Press::down(e.position, gpui::Point::default()) });
                let raised = raised.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs_f64(secs)).await;
                    let _ = this.update(cx, |this, cx| {
                        let held = this.plugins().get(&pane).is_some_and(|h| h.presses.borrow_mut().get_mut(&key).is_some_and(|p| p.token == token && p.from.is_some() && !std::mem::replace(&mut p.began, true)));
                        if held {
                            this.plugin_raise(&pane, &id, &raised, &serde_json::json!({}), cx);
                            cx.notify();
                        }
                    });
                }).detach();
            }))
            .into_any_element()
    }
}

/// Counts presses so a long press's timer knows the press it was started for is the one still held.
static PRESS_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One press on a gesture view, by `<node id>#<modifier index>`: where it began while the button is down (global),
/// where that is in the view's own points, whether it has become a drag (or, for a long press, fired), the last
/// velocity sample and its pointer speed.
#[derive(Default)]
pub struct Press {
    from: Option<gpui::Point<Pixels>>,
    start: gpui::Point<Pixels>,
    began: bool,
    sample: Option<(gpui::Point<Pixels>, std::time::Instant)>,
    velocity: (f32, f32),
    token: u64,
}

impl Press {
    /// A press at `at`, on a view drawn at `origin`.
    fn down(at: gpui::Point<Pixels>, origin: gpui::Point<Pixels>) -> Self {
        Press { from: Some(at), start: at - origin, sample: Some((at, std::time::Instant::now())), ..Default::default() }
    }

    /// Notes the pointer at `at` at `now`; the speed is taken over at least 16 ms, so a burst of moves in one frame is not noise.
    fn track(&mut self, at: gpui::Point<Pixels>, now: std::time::Instant) {
        if let Some((was, when)) = self.sample {
            let dt = now.duration_since(when).as_secs_f32();
            if dt >= 0.016 {
                self.velocity = (f32::from(at.x - was.x) / dt, f32::from(at.y - was.y) / dt);
                self.sample = Some((at, now));
            }
        }
    }

    /// SwiftUI's DragGesture value for the pointer at `at` at `now`, a press begun at `from`, on a view drawn at
    /// `origin`: the speed is zero when the pointer has rested for 100 ms.
    fn value(&self, from: gpui::Point<Pixels>, at: gpui::Point<Pixels>, origin: gpui::Point<Pixels>, now: std::time::Instant) -> Json {
        let resting = self.sample.is_some_and(|(_, when)| now.duration_since(when) > std::time::Duration::from_millis(100));
        let v = if resting { (0., 0.) } else { self.velocity };
        drag_value((f32::from(self.start.x), f32::from(self.start.y)), (f32::from((at - origin).x), f32::from((at - origin).y)), (f32::from((at - from).x), f32::from((at - from).y)), v)
    }
}

/// A DragGesture's value as the script reads it: points in the view's own space, `translation` and `velocity` as sizes.
fn drag_value(start: (f32, f32), at: (f32, f32), by: (f32, f32), velocity: (f32, f32)) -> Json {
    serde_json::json!({
        "location": {"x": at.0, "y": at.1},
        "startLocation": {"x": start.0, "y": start.1},
        "translation": {"width": by.0, "height": by.1},
        "velocity": {"width": velocity.0, "height": velocity.1},
    })
}

/// SwiftUI's `AccessibilityTraits` names.
const A11Y_TRAITS: &[&str] = &[
    "allowsDirectInteraction", "causesPageTurn", "isButton", "isHeader", "isImage", "isKeyboardKey", "isLink", "isModal", "isSearchField", "isSelected",
    "isStaticText", "isSummaryElement", "isTabBar", "isToggle", "playsSound", "startsMediaSession", "updatesFrequently",
];

/// `accessibilityAddTraits`' argument, one trait name or a list; None when any name is not SwiftUI's.
fn a11y_traits(arg: &Json) -> Option<Vec<&str>> {
    let names: Vec<&str> = match arg {
        Json::String(s) => vec![s.as_str()],
        Json::Array(a) => a.iter().map(Json::as_str).collect::<Option<_>>()?,
        _ => return None,
    };
    names.iter().all(|t| A11Y_TRAITS.contains(t)).then_some(names)
}

/// The accessibility role the traits give: the first that has one, in the order VoiceOver would announce it. The
/// other traits (`playsSound`, `isSummaryElement` and the rest) have no AccessKit role and change nothing here.
/// `isModal` is the nearest role, a dialog: gpui sets no modal flag.
fn a11y_role(traits: &[&str]) -> Option<gpui::Role> {
    [
        ("isModal", gpui::Role::Dialog), ("isHeader", gpui::Role::Heading), ("isButton", gpui::Role::Button), ("isLink", gpui::Role::Link),
        ("isImage", gpui::Role::Image), ("isSearchField", gpui::Role::SearchInput), ("isToggle", gpui::Role::Switch), ("isTabBar", gpui::Role::TabList),
        ("isStaticText", gpui::Role::Label),
    ].into_iter().find(|(t, _)| traits.contains(t)).map(|(_, r)| r)
}

/// A MagnifyGesture's scale after a pinch step of `delta` from `was`: AppKit's `magnification` is the change to add
/// to the current scale (0.1 is 10% of the original size more), so steps sum rather than multiply.
pub(crate) fn magnified(was: f32, delta: f32) -> f32 {
    was + delta
}

/// A gesture modifier's argument `{<Gesture> = {...}}`: the gesture's name and its table.
fn gesture_of(arg: &Json) -> Option<(&str, &Json)> {
    let g = arg.as_object().filter(|g| g.len() == 1)?;
    g.iter().next().map(|(k, v)| (k.as_str(), v))
}

/// Whether gesture table `g` has at least one of `closures`, each of which must be an action table when present.
fn has_closure(g: &Json, closures: &[&str]) -> bool {
    closures.iter().any(|c| g.get(c).is_some_and(Json::is_object)) && closures.iter().all(|c| g.get(c).is_none_or(Json::is_object))
}

/// A tap gesture's count from its argument, `{count?, <closure>}` with `closure` an action table: SwiftUI's
/// `count`, 1 when absent; None when the closure is missing or the count is not a whole number of at least 1.
fn tap_count(arg: &Json, closure: &str) -> Option<usize> {
    arg.get(closure).filter(|a| a.is_object())?;
    match arg.get("count") {
        None => Some(1),
        Some(c) => c.as_f64().filter(|c| *c >= 1. && c.fract() == 0.).map(|c| c as usize),
    }
}

/// The count of every tap gesture (`onTapGesture`, `SpatialTapGesture`) on node `n`.
fn tap_counts(n: &ViewNode) -> Vec<usize> {
    n.modifiers().filter_map(|m| {
        if let Some(t) = m.get("onTapGesture") {
            return tap_count(t, "action");
        }
        let g = ["gesture", "simultaneousGesture", "highPriorityGesture"].iter().find_map(|k| m.get(*k))?;
        gesture_of(g).filter(|(k, _)| *k == "SpatialTapGesture").and_then(|(_, g)| tap_count(g, "onEnded"))
    }).collect()
}

/// Whether the click numbered `clicks` in a run of quick clicks completes a tap of `count`: every `count`th, so a
/// single tap takes each click of a quick run and a double tap the second and fourth.
fn taps(clicks: usize, count: usize) -> bool {
    clicks % count == 0
}

/// SwiftUI's `DragGesture()` default minimum distance.
const DRAG_START: f32 = 10.;

/// Whether a press that has moved `delta` from where it began is past `min` points, a drag yet.
fn drag_started(delta: gpui::Point<Pixels>, min: f32) -> bool {
    f32::from(delta.x).hypot(f32::from(delta.y)) >= min
}

/// `font`'s argument as a size and a weight: a text style's name, or `{size, weight, design}` /
/// `{style, weight}`.
fn font_of(arg: &Json) -> Option<(f32, f32)> {
    match arg {
        Json::String(s) => text_style(s),
        Json::Object(d) => {
            let w = d.get("weight").and_then(Json::as_str).map(|w| weight(Some(w)).0);
            match (d.get("size").and_then(Json::as_f64), d.get("style").and_then(Json::as_str).and_then(text_style)) {
                (Some(size), _) => Some((size as f32, w.unwrap_or(400.))),
                (None, Some((size, sw))) => Some((size, w.unwrap_or(sw))),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `frame`'s box around `el`: its sizes, and its content placed by `alignment` (leading when
/// absent, as WheelUI's frame defaults, not SwiftUI's centre).
/// A `clipShape`'s corners as SwiftUI's `UnevenRoundedRectangle` names them, top leading, top
/// trailing, bottom leading, bottom trailing, each absent one 0; None when it names none.
fn corner_radii(arg: &Json) -> Option<[f32; 4]> {
    let r = ["topLeadingRadius", "topTrailingRadius", "bottomLeadingRadius", "bottomTrailingRadius"].map(|k| arg.get(k).and_then(Json::as_f64));
    r.iter().any(Option::is_some).then(|| r.map(|v| v.unwrap_or(0.) as f32))
}

/// The corners a later `clipShape` of the same bounds gives a background. GPUI clips to a rectangle only, so
/// the background has to round itself.
fn rounding_after<'a>(rest: impl Iterator<Item = &'a Map<String, Json>>) -> Option<[f32; 4]> {
    rest.take_while(|m| !["padding", "frame", "containerRelativeFrame", "background"].iter().any(|k| m.contains_key(*k)))
        .find_map(|m| m.get("clipShape"))
        .and_then(|c| c.get("cornerRadius").and_then(Json::as_f64).map(|r| [r as f32; 4]).or_else(|| corner_radii(c)))
}

/// Where a frame puts its content along an axis.
#[derive(Debug, PartialEq)]
enum Edge {
    Start,
    Center,
    End,
}

/// A SwiftUI `Alignment`'s horizontal and then vertical edge.
fn alignment_edges(name: &str) -> Option<(Edge, Edge)> {
    use Edge::{Center, End, Start};
    Some(match name {
        "center" => (Center, Center),
        "leading" => (Start, Center),
        "trailing" => (End, Center),
        "top" => (Center, Start),
        "bottom" => (Center, End),
        "topLeading" => (Start, Start),
        "topTrailing" => (End, Start),
        "bottomLeading" => (Start, End),
        "bottomTrailing" => (End, End),
        _ => return None,
    })
}

fn frame(d: &Map<String, Json>, el: gpui::AnyElement, env: Env, wide: bool, fills: bool) -> gpui::AnyElement {
    let len = |k: &str| d.get(k).and_then(|v| if v.as_str() == Some("infinity") { Some(f32::INFINITY) } else { v.as_f64().map(|f| f as f32) });
    let mut b = div().flex().flex_col();
    let (across, down) = d.get("alignment").and_then(Json::as_str).and_then(alignment_edges).unwrap_or((Edge::Start, Edge::Center));
    b = match across {
        Edge::Start => b.items_start(),
        Edge::Center => b.items_center(),
        Edge::End => b.items_end(),
    };
    b = match down {
        Edge::Start => b.justify_start(),
        Edge::Center => b.justify_center(),
        Edge::End => b.justify_end(),
    };
    if wide && len("width").is_none() { b = greedy(b, env) }
    if let Some(w) = len("width") { b = b.w(px(w)).flex_none() }
    if let Some(h) = len("height") { b = b.h(px(h)) }
    // SwiftUI sizes a frame to its ideal where nothing is proposed, which here is a ViewThatFits' measure.
    if env.ideal && len("width").is_none() && let Some(w) = len("idealWidth") { b = b.w(px(w)) }
    if env.ideal && len("height").is_none() && let Some(h) = len("idealHeight") { b = b.h(px(h)) }
    if let Some(w) = len("minWidth") { b = b.min_w(px(w)) }
    if let Some(h) = len("minHeight") { b = b.min_h(px(h)) }
    match len("maxWidth") {
        Some(w) if w.is_infinite() => b = greedy(b, env),
        Some(w) => b = greedy(b.max_w(px(w)), env),
        None => {}
    }
    match len("maxHeight") {
        Some(h) if h.is_infinite() => b = b.flex_1().min_h_0(),
        Some(h) => b = b.max_h(px(h)),
        // Content that takes the height passes it on when the frame sets none of its own.
        None if fills && len("height").is_none() => b = tall(b, env),
        None => {}
    }
    b.child(el).into_any_element()
}

/// The style a `Text{markdown = true}` gives an inline mark: a link in the accent colour and
/// underlined, inline code on a chip as the transcript draws it; the rest keeps the text's colour.
fn inline_style(mark: &wheel_gpui_core::markdown::Mark) -> HighlightStyle {
    let mut style = HighlightStyle::default();
    if mark.bold {
        style.font_weight = Some(FontWeight::BOLD);
    }
    if mark.italic {
        style.font_style = Some(FontStyle::Italic);
    }
    if mark.strike {
        style.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None });
    }
    if mark.code {
        style.background_color = Some(rgb(wheel_gpui_core::racks::CODE_CHIP_BG).into());
    }
    if mark.link.is_some() {
        style.color = Some(rgb(ACCENT).into());
        style.underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
    }
    style
}

/// The file a page's image `url` names on wheeld's machine: a `file://` URL's path, unescaped;
/// None for any other address.
pub fn file_url_path(url: &str) -> Option<String> {
    url.strip_prefix("file://").filter(|p| p.starts_with('/')).map(wheel_gpui_core::chat_links::unescape)
}

/// The file a page's Image `url` names and the server it is on: `file:///<path>` is on the pane's
/// own server (`""`), `file://<server>/<path>` on another the client is connected to
/// (docs/plugin-runtime.md, Other servers). None for any other address.
pub fn page_file(url: &str) -> Option<(String, String)> {
    if let Some(path) = file_url_path(url) {
        return Some((String::new(), path));
    }
    let (server, path) = url.strip_prefix("file://")?.split_once('/')?;
    (!server.is_empty()).then(|| (server.to_owned(), wheel_gpui_core::chat_links::unescape(&format!("/{path}"))))
}

/// Whether `s` starts with a URL scheme, so the system can open it.
fn has_scheme(s: &str) -> bool {
    s.split_once(':').is_some_and(|(scheme, rest)| !rest.is_empty() && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)))
}

/// Whether Image node `n` is `resizable`: it takes the size it is offered rather than its pixels'.
fn resizable(n: &ViewNode) -> bool {
    n.modifiers().any(|m| m.get("resizable").and_then(Json::as_bool) == Some(true))
}

/// `aspectRatio`'s argument, `{ratio?, contentMode}`: the ratio (None: the content's own) and the mode, fit when absent;
/// None for a ratio that is not a positive number or a mode SwiftUI does not name.
fn aspect_ratio(arg: &Json) -> Option<(Option<f32>, ContentMode)> {
    let d = arg.as_object()?;
    let ratio = match d.get("ratio") {
        None => None,
        Some(r) => Some(r.as_f64().filter(|r| r.is_finite() && *r > 0.)? as f32),
    };
    let mode = match d.get("contentMode").map(Json::as_str) {
        None | Some(Some("fit")) => ContentMode::Fit,
        Some(Some("fill")) => ContentMode::Fill,
        _ => return None,
    };
    Some((ratio, mode))
}

/// A `containerRelativeFrame`'s argument, `{axes, count?, span?, spacing?, alignment?}`, as SwiftUI's
/// `containerRelativeFrame(_:count:span:spacing:alignment:)`.
#[derive(Debug, PartialEq)]
struct RelativeFrame {
    horizontal: bool,
    vertical: bool,
    count: Option<f32>,
    span: f32,
    spacing: f32,
    alignment: String,
}

impl RelativeFrame {
    /// The length along an axis whose container is `len` long: all of it, or with `count`, `span` of the `count`
    /// equal parts the container holds `spacing` apart, with the spacing between the parts it spans.
    fn length(&self, len: f32) -> f32 {
        match self.count {
            None => len,
            Some(c) => ((len - self.spacing * (c - 1.)) / c * self.span + self.spacing * (self.span - 1.)).max(0.),
        }
    }
}

/// `containerRelativeFrame`'s argument; None without an axis, or with a `count` or `span` that is not a whole number
/// from 1 (a `span` above `count` is `count`). The alignment is SwiftUI's centre when absent.
fn container_relative(arg: &Json) -> Option<RelativeFrame> {
    let (horizontal, vertical) = relative_axes(arg)?;
    let whole = |k: &str| -> Option<Option<f32>> {
        match arg.get(k) {
            None => Some(None),
            Some(v) => v.as_f64().filter(|f| *f >= 1. && f.fract() == 0.).map(|f| Some(f as f32)),
        }
    };
    let count = whole("count")?;
    let span = whole("span")?.unwrap_or(1.).min(count.unwrap_or(1.));
    let spacing = match arg.get("spacing") { None => 0., Some(v) => v.as_f64()? as f32 };
    let alignment = arg.get("alignment").and_then(Json::as_str).unwrap_or("center").to_owned();
    Some(RelativeFrame { horizontal, vertical, count, span, spacing, alignment })
}

/// The axes node `n` bounds as a `containerRelativeFrame` container, as (horizontal, vertical). The containers are
/// SwiftUI's that this client draws: a List, Form, Table, Tabs, NavigationStack and each NavigationSplitView column. A
/// container bounds an axis only where its length does not come from its content (it takes the length offered, or a
/// frame fixes it), so a view sized against it never sizes it: a horizontal List leaves the height to the container
/// outside it. A sheet and a popover size to their content here, so they bound neither.
fn container_axes(tree: &ViewTree, n: &ViewNode) -> (bool, bool) {
    // A split view's column takes the part of the split it is given, whatever it holds.
    if ancestors(&n.id).next().and_then(|p| tree.node(p)).is_some_and(|p| p.component == "NavigationSplitView") {
        return (true, true);
    }
    if !matches!(n.component.as_str(), "List" | "Form" | "Table" | "Tabs" | "NavigationStack") {
        return (false, false);
    }
    let fixed = |axis: &str, vertical: bool| n.modifiers().any(|m| {
        m.get("frame").and_then(|f| f.get(axis)).is_some_and(Json::is_number) || m.get("containerRelativeFrame").and_then(relative_axes).is_some_and(|(h, v)| if vertical { v } else { h })
    });
    (wide(tree, n) || fixed("width", false), tree.stretches(n) || fixed("height", true))
}

/// A probe filling its `relative` parent that hands `seen` the parent's drawn size once layout is done.
fn size_probe(seen: impl FnOnce((f32, f32), &mut App) + 'static) -> impl IntoElement {
    gpui::canvas(move |b, _, cx| seen((b.size.width.as_f32(), b.size.height.as_f32()), cx), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

/// `v` to the nearest quarter point, so a size that settles at a fraction does not raise again for float noise.
fn quarter(v: f32) -> f32 {
    (v * 4.).round() / 4.
}

/// How a view of a set shape takes what it is offered, as SwiftUI's `ContentMode`, and `Stretch`, a `resizable`
/// Image's: the whole offer, whatever its shape.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ContentMode {
    Stretch,
    Fit,
    Fill,
}

/// The size a view takes when offered `w` × `h` (None: nothing proposed on that axis), as SwiftUI sizes a resizable
/// Image or an `aspectRatio`: `natural` is its size with nothing proposed, `ratio` its width over height (None: the
/// natural one's). Fit is the largest of that shape inside the offer, fill the smallest that covers it.
pub fn proportion(w: Option<f32>, h: Option<f32>, natural: (f32, f32), ratio: Option<f32>, mode: ContentMode) -> (f32, f32) {
    let (nw, nh) = natural;
    let r = ratio.or_else(|| (nw > 0. && nh > 0.).then(|| nw / nh));
    match (mode, r) {
        (ContentMode::Stretch, _) | (_, None) => (w.unwrap_or(nw), h.unwrap_or(nh)),
        (_, Some(r)) => match (w, h) {
            (Some(w), Some(h)) => {
                // The height bounds a fit when the offer is wider than the shape, the width bounds a fill.
                if (w / h > r) == (mode == ContentMode::Fit) { (h * r, h) } else { (w, w / r) }
            }
            (Some(w), None) => (w, w / r),
            (None, Some(h)) => (h * r, h),
            (None, None) => (nw, nw / r),
        },
    }
}

/// Where a `Proportioned` view's size with nothing proposed comes from.
enum Natural {
    Known((f32, f32)),
    /// An element of that size, laid out only to measure it.
    Measure(gpui::AnyElement),
    /// Its child's, as the last frame measured it: a change draws once more.
    Child,
}

/// A view sized as SwiftUI proposes, through GPUI's measured layout: the space the parent offers is the proposal, and
/// `proportion` answers it. Its child is laid out at the size chosen.
struct Proportioned {
    id: gpui::ElementId,
    /// Where `naturals` keeps the child's measured size, for `Natural::Child`.
    key: Option<String>,
    child: Option<gpui::AnyElement>,
    natural: Natural,
    ratio: Option<f32>,
    mode: ContentMode,
    naturals: Rc<RefCell<HashMap<String, (f32, f32)>>>,
}

impl IntoElement for Proportioned {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

const UNPROPOSED: gpui::Size<gpui::AvailableSpace> = gpui::Size { width: gpui::AvailableSpace::MaxContent, height: gpui::AvailableSpace::MaxContent };

impl gpui::Element for Proportioned {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
        let natural = match &mut self.natural {
            Natural::Known(s) => Some(*s),
            Natural::Measure(el) => {
                let s = el.layout_as_root(UNPROPOSED, window, cx);
                Some((f32::from(s.width), f32::from(s.height)))
            }
            Natural::Child => self.key.as_ref().and_then(|k| self.naturals.borrow().get(k).copied()),
        }
        .unwrap_or((0., 0.));
        let (ratio, mode) = (self.ratio, self.mode);
        // A flex box first sizes it with nothing proposed along its axis; no minimum lets the box shrink it to the
        // offer. A fill keeps its size and overflows, as SwiftUI's does.
        let mut style = gpui::Style::default();
        if self.mode == ContentMode::Fill {
            style.flex_shrink = 0.;
        } else {
            style.min_size = gpui::size(px(0.).into(), px(0.).into());
        }
        // A stretch takes all the space it is offered, past its natural size too: a box sizes it from its natural size
        // first, which left a picture smaller than its frame at its own height.
        if self.mode == ContentMode::Stretch {
            style.flex_grow = 1.;
            style.align_self = Some(gpui::AlignSelf::Stretch);
        }
        let layout = window.request_measured_layout(style, move |known, space, _, _| {
            // A min-content or max-content offer proposes nothing on that axis: the size follows from the other, as a
            // picture's does. The zero minimum above is what lets a flex box shrink it.
            let offer = |k: Option<Pixels>, s: gpui::AvailableSpace| k.map(f32::from).or(match s {
                gpui::AvailableSpace::Definite(p) => Some(f32::from(p)),
                gpui::AvailableSpace::MinContent | gpui::AvailableSpace::MaxContent => None,
            });
            let (w, h) = proportion(offer(known.width, space.width), offer(known.height, space.height), natural, ratio, mode);
            gpui::size(known.width.unwrap_or(px(w)), known.height.unwrap_or(px(h)))
        });
        (layout, ())
    }

    fn prepaint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: gpui::Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let Some(child) = self.child.as_mut() else { return };
        if let (Natural::Child, Some(key)) = (&self.natural, &self.key) {
            let s = child.layout_as_root(UNPROPOSED, window, cx);
            let measured = (f32::from(s.width), f32::from(s.height));
            let old = self.naturals.borrow_mut().insert(key.clone(), measured);
            if old.is_none_or(|(w, h)| (w - measured.0).abs() >= 0.5 || (h - measured.1).abs() >= 0.5) {
                window.request_animation_frame();
            }
        }
        child.layout_as_root(gpui::Size { width: gpui::AvailableSpace::Definite(bounds.size.width), height: gpui::AvailableSpace::Definite(bounds.size.height) }, window, cx);
        child.prepaint_at(bounds.origin, window, cx);
    }

    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: gpui::Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        if let Some(child) = self.child.as_mut() {
            child.paint(window, cx);
        }
    }
}

/// A tween between two lists of numbers, drawn while its `animation`'s `value` stays the one it started with.
pub struct Tween {
    shape: Vec<&'static str>,
    from: Vec<f32>,
    to: Vec<f32>,
    value: Json,
    start: std::time::Instant,
    delay: f32,
    dur: f32,
    curve: String,
}

impl Tween {
    fn at_rest(shape: &[&'static str], to: &[f32], value: &Json) -> Self {
        Tween { shape: shape.to_vec(), from: to.to_vec(), to: to.to_vec(), value: value.clone(), start: std::time::Instant::now(), delay: 0., dur: 0., curve: String::new() }
    }

    /// The numbers drawn at `now`, and whether the tween has not ended.
    pub fn value(&self, now: std::time::Instant) -> (Vec<f32>, bool) {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() - self.delay) / self.dur.max(f32::EPSILON);
        let moving = self.dur > 0. && t < 1.;
        let t = t.clamp(0., 1.);
        let e = match self.curve.as_str() {
            "linear" => t,
            "easeIn" => t * t,
            "easeOut" => 1. - (1. - t) * (1. - t),
            _ => if t < 0.5 { 2. * t * t } else { 1. - (-2. * t + 2.).powi(2) / 2. },
        };
        (self.from.iter().zip(&self.to).map(|(a, b)| a + (b - a) * e).collect(), moving)
    }
}

/// The numbers modifier `name` animates in `arg` and what each is called, or None when it has none.
fn tween_numbers(name: &str, arg: &Json) -> Option<(Vec<&'static str>, Vec<f32>)> {
    let keys: &[&'static str] = match name {
        "opacity" => return arg.as_f64().map(|o| (vec!["opacity"], vec![o as f32])),
        "offset" => &["x", "y"],
        "frame" => &["width", "height"],
        _ => return None,
    };
    let present: Vec<(&'static str, f32)> = keys.iter().filter_map(|k| arg.get(*k).and_then(Json::as_f64).map(|v| (*k, v as f32))).collect();
    (!present.is_empty()).then(|| present.into_iter().unzip())
}

/// `arg` with the numbers `tween_numbers` read replaced by `values`.
fn tween_arg(name: &str, arg: &Json, shape: &[&'static str], values: &[f32]) -> Json {
    if name == "opacity" {
        return Json::from(f64::from(values[0]));
    }
    let mut out = arg.clone();
    for (k, v) in shape.iter().zip(values) {
        out[*k] = Json::from(f64::from(*v));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::prelude::*;
    #[allow(unused_imports)]
    use serde_json::{Value as Json, json};

    #[test]
    fn a_shape_fits_inside_or_covers_the_offer() {
        // A 486x1018 image offered a 600x400 pane: fit draws it whole, 400 tall; fill covers the width.
        let tall = (486., 1018.);
        let (w, h) = proportion(Some(600.), Some(400.), tall, None, ContentMode::Fit);
        assert!((h - 400.).abs() < 0.01 && (w - 400. * 486. / 1018.).abs() < 0.01, "{w}x{h}");
        let (w, h) = proportion(Some(600.), Some(400.), tall, None, ContentMode::Fill);
        assert!((w - 600.).abs() < 0.01 && (h - 600. * 1018. / 486.).abs() < 0.01, "{w}x{h}");
        // A wide shape in the same offer: the width bounds the fit.
        assert_eq!(proportion(Some(600.), Some(400.), (0., 0.), Some(3.), ContentMode::Fit), (600., 200.));
        assert_eq!(proportion(Some(600.), Some(400.), (0., 0.), Some(3.), ContentMode::Fill), (1200., 400.));
        // Only a width offered: the shape gives the height. Nothing offered: its own size.
        assert_eq!(proportion(Some(300.), None, (100., 50.), None, ContentMode::Fit), (300., 150.));
        assert_eq!(proportion(None, None, (100., 50.), None, ContentMode::Fit), (100., 50.));
        assert_eq!(proportion(None, None, (100., 50.), Some(1.), ContentMode::Fit), (100., 100.));
        // A resizable image takes the offer whatever its shape, and its own size where nothing is offered.
        assert_eq!(proportion(Some(600.), Some(400.), tall, None, ContentMode::Stretch), (600., 400.));
        // A zero offer on one axis (a flex box's min-content) fits nothing and fills by the other axis.
        assert_eq!(proportion(Some(240.), Some(0.), (100., 200.), None, ContentMode::Fit), (0., 0.));
        assert_eq!(proportion(Some(240.), Some(0.), (100., 200.), None, ContentMode::Fill), (240., 480.));
        assert_eq!(proportion(Some(600.), None, tall, None, ContentMode::Stretch), (600., 1018.));
    }

    #[test]
    fn a_container_relative_frame_takes_its_share_of_the_container() {
        let r = |v: Json| container_relative(&v);
        // The whole length; then two parts 8 apart of a 408 pt List, 200 each; spanning both gives all 408.
        assert_eq!(r(serde_json::json!({"axes": "horizontal"})).unwrap().length(408.), 408.);
        assert_eq!(r(serde_json::json!({"axes": "horizontal", "count": 2, "spacing": 8})).unwrap().length(408.), 200.);
        assert_eq!(r(serde_json::json!({"axes": "horizontal", "count": 2, "span": 2, "spacing": 8})).unwrap().length(408.), 408.);
        // A span above the count is the count; the alignment is the centre when absent.
        let both = r(serde_json::json!({"axes": ["horizontal", "vertical"], "count": 3, "span": 5})).unwrap();
        assert!(both.horizontal && both.vertical && both.span == 3. && both.alignment == "center", "{both:?}");
        // No axis, an unknown axis, a count that is not a whole number from 1: the warning marker.
        for bad in [serde_json::json!({}), serde_json::json!({"axes": "depth"}), serde_json::json!({"axes": "horizontal", "count": 0}), serde_json::json!({"axes": "vertical", "count": 1.5})] {
            assert!(r(bad.clone()).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_drag_preview_gives_up_its_text_lines_in_reading_order() {
        let mut tree = ViewTree::default();
        tree.reconcile(&wheel_luau::PaneNode::from_json(serde_json::json!({"component": "Column", "children": [
            {"component": "Row", "children": [{"component": "Icon", "name": "film"}, {"component": "Text", "text": "clip-a.mp4"}]},
            {"component": "Text", "text": "0:12"}, {"component": "Text", "text": ""},
        ]})).unwrap());
        assert_eq!(preview_lines(&tree, tree.node("root").unwrap()), ["clip-a.mp4", "0:12"]);
    }

    #[test]
    fn a_container_bounds_only_the_axes_its_content_does_not_size() {
        let mut tree = ViewTree::default();
        tree.reconcile(&wheel_luau::PaneNode::from_json(serde_json::json!({"component": "Column", "children": [
            {"component": "List", "direction": "horizontal", "children": [{"component": "Text", "text": "a"}]},
            {"component": "List", "children": [{"component": "Text", "text": "b"}]},
            {"component": "NavigationSplitView", "children": [{"component": "Column", "children": []}, {"component": "Column", "children": []}]},
        ]})).unwrap());
        let axes = |id: &str| container_axes(&tree, tree.node(id).unwrap());
        // A horizontal List's height is its content's, so a view inside it takes its height from the page.
        assert_eq!(axes("root/List0"), (true, false));
        assert_eq!(axes("root/List1"), (true, true));
        assert_eq!(axes("root"), (false, false), "a Column is no container");
        assert_eq!(axes("root/NavigationSplitView0/Column0"), (true, true), "a split view's column is one, sized by the split");
    }

    /// Pictures laid out by GPUI as a scrolling page lays them out: a 256 px one, resizable and scaledToFit in a frame of
    /// maxWidth 64, and its node, are 64 tall; a 486x1018 one in frame maxWidth and maxHeight infinity inside a 240x160
    /// box draws whole, 160 tall.
    #[gpui::test]
    fn a_fitted_image_and_its_frame_take_the_fitted_size(cx: &mut gpui::TestAppContext) {
        type Seen = Rc<RefCell<HashMap<&'static str, (f32, f32)>>>;
        struct Page(Seen);
        fn probe(seen: &Seen, name: &'static str) -> impl IntoElement {
            let seen = seen.clone();
            gpui::canvas(move |b, _, _| { seen.borrow_mut().insert(name, (f32::from(b.size.width), f32::from(b.size.height))); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full()
        }
        const ENV: Env = Env { color: 0, size: BODY, disabled: false, in_row: false, in_form: false, plain_fields: false, ideal: false, control: ControlSize::Regular, tint: None };
        /// The Image as `Draw` builds it, `resizable` then `scaledToFit`, in a frame of `d`, in its node's wrapper.
        fn picture(seen: &Seen, name: &'static str, natural: (f32, f32), d: serde_json::Value) -> gpui::Div {
            let naturals = Rc::new(RefCell::new(HashMap::new()));
            let stretch = Proportioned { id: name.into(), key: None, child: Some(div().size_full().relative().child(probe(seen, name)).into_any_element()),
                natural: Natural::Known(natural), ratio: None, mode: ContentMode::Stretch, naturals: naturals.clone() };
            let fit = Proportioned { id: format!("{name}-fit").into(), key: Some(name.into()), child: Some(div().size_full().flex().flex_col().items_center().justify_center().child(stretch).into_any_element()),
                natural: Natural::Known(natural), ratio: None, mode: ContentMode::Fit, naturals };
            let fills = d.get("maxHeight").is_some();
            let framed = frame(d.as_object().unwrap(), fit.into_any_element(), ENV, true, fills);
            let node = greedy(div().relative().flex().flex_col().items_start(), ENV);
            if fills { tall(node, ENV) } else { node }.child(framed)
        }
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let icon = picture(&self.0, "icon", (256., 256.), serde_json::json!({"maxWidth": 64})).child(probe(&self.0, "node"));
                let tall_one = div().w(px(240.)).h(px(160.)).flex().flex_col().items_start()
                    .child(picture(&self.0, "tall", (486., 1018.), serde_json::json!({"maxWidth": "infinity", "maxHeight": "infinity", "alignment": "center"})));
                // In a scrolling page, as the gallery is, its column has no height to offer.
                div().id("page").size_full().overflow_y_scroll().child(div().w(px(400.)).flex().flex_col().items_start().child(icon).child(tall_one))
            }
        }
        let seen: Seen = Rc::default();
        let (_, cx) = cx.add_window_view(|_, _| Page(seen.clone()));
        for _ in 0..3 {
            cx.update(|window, cx| window.draw(cx).clear());
        }
        let seen = seen.borrow();
        assert_eq!(seen.get("icon"), Some(&(64., 64.)), "{seen:?}");
        assert_eq!(seen.get("node").map(|s| s.1), Some(64.), "{seen:?}");
        let (w, h) = seen["tall"];
        assert!((h - 160.).abs() < 0.5 && (w - 160. * 486. / 1018.).abs() < 0.5, "{seen:?}");
    }

    /// A resizable picture smaller than its frame fills the frame, as SwiftUI's `.resizable().frame(width:height:)` does: a
    /// 100x50 one in a 300x150 frame draws 300x150 from the frame's top, not 50 tall and centred.
    #[gpui::test]
    fn a_resizable_image_smaller_than_its_frame_fills_it(cx: &mut gpui::TestAppContext) {
        type Seen = Rc<RefCell<Option<gpui::Bounds<Pixels>>>>;
        struct Page(Seen);
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let seen = self.0.clone();
                let probe = gpui::canvas(move |b, _, _| { *seen.borrow_mut() = Some(b); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full();
                let image = Proportioned { id: "small".into(), key: None, child: Some(div().size_full().relative().child(probe).into_any_element()),
                    natural: Natural::Known((100., 50.)), ratio: None, mode: ContentMode::Stretch, naturals: Rc::default() };
                const ENV: Env = Env { color: 0, size: BODY, disabled: false, in_row: false, in_form: false, plain_fields: false, ideal: false, control: ControlSize::Regular, tint: None };
                let framed = frame(serde_json::json!({"width": 300, "height": 150, "alignment": "center"}).as_object().unwrap(), image.into_any_element(), ENV, false, false);
                div().size_full().flex().flex_col().items_start().child(framed)
            }
        }
        let seen: Seen = Rc::default();
        let (_, cx) = cx.add_window_view(|_, _| Page(seen.clone()));
        for _ in 0..3 {
            cx.update(|window, cx| window.draw(cx).clear());
        }
        let b = seen.borrow().expect("the picture drew");
        assert_eq!((f32::from(b.size.width), f32::from(b.size.height), f32::from(b.origin.y)), (300., 150., 0.), "{b:?}");
    }

    #[test]
    fn a_spacer_takes_a_rows_width_and_leaves_a_column_narrow() {
        let mut tree = ViewTree::default();
        tree.reconcile(&wheel_luau::PaneNode::from_json(serde_json::json!({"component": "Column", "children": [
            {"component": "Row", "children": [{"component": "Text", "text": "a"}, {"component": "Spacer"}, {"component": "Text", "text": "b"}]},
            {"component": "Column", "children": [{"component": "Text", "text": "c"}, {"component": "Spacer"}]},
        ]})).unwrap());
        let n = |id: &str| tree.node(id).unwrap();
        // In the Row, the Spacer is the child that takes the width, so the Row adds no trailing spacer to share it with.
        assert!(wide(&tree, n("root/Row0/Spacer0")));
        assert!(!wide(&tree, n("root/Column0")), "a Column holding a Spacer stays as wide as its content");
    }

    #[test]
    fn a_frame_alignment_names_both_edges() {
        assert_eq!(alignment_edges("topLeading"), Some((Edge::Start, Edge::Start)));
        assert_eq!(alignment_edges("bottomTrailing"), Some((Edge::End, Edge::End)));
        assert_eq!(alignment_edges("top"), Some((Edge::Center, Edge::Start)));
        assert_eq!(alignment_edges("nowhere"), None);
    }

    #[test]
    fn a_tween_runs_from_the_old_numbers_to_the_new_and_ends() {
        let start = std::time::Instant::now();
        let t = Tween { shape: vec!["opacity"], from: vec![0.], to: vec![1.], value: Json::Null, start, delay: 0.5, dur: 1., curve: "linear".into() };
        let at = |s: f32| t.value(start + std::time::Duration::from_secs_f32(s));
        assert_eq!(at(0.25), (vec![0.], true), "it waits out its delay");
        let (v, moving) = at(1.0);
        assert!((v[0] - 0.5).abs() < 1e-3 && moving, "half way at the delay plus half the duration: {v:?}");
        assert_eq!(at(2.0), (vec![1.], false));
        assert_eq!(tween_numbers("frame", &serde_json::json!({"width": 10, "maxHeight": "infinity"})), Some((vec!["width"], vec![10.])));
        assert_eq!(tween_arg("offset", &serde_json::json!({"x": 1, "y": 2}), &["x", "y"], &[3., 4.]), serde_json::json!({"x": 3.0, "y": 4.0}));
    }

    #[test]
    fn aspect_ratio_reads_swiftuis_arguments() {
        assert_eq!(aspect_ratio(&serde_json::json!({"contentMode": "fill"})), Some((None, ContentMode::Fill)));
        assert_eq!(aspect_ratio(&serde_json::json!({"ratio": 1.5, "contentMode": "fit"})), Some((Some(1.5), ContentMode::Fit)));
        assert_eq!(aspect_ratio(&serde_json::json!({"ratio": 0})), None);
        assert_eq!(aspect_ratio(&serde_json::json!({"contentMode": "cover"})), None);
    }

    #[test]
    fn a_button_takes_the_width_when_its_label_does() {
        let node = |component: &str, props: serde_json::Value| wheel_luau::PaneNode { component: component.into(), props: props.as_object().unwrap().clone(), children: vec![] };
        let button = |child: wheel_luau::PaneNode| {
            let mut b = node("Button", serde_json::json!({ "action": { "type": "open" } }));
            b.props.insert("child".into(), child.to_json());
            b
        };
        for (label, wide_label) in [
            (node("Image", serde_json::json!({ "url": "file:///a.png", "modifiers": [{ "resizable": true }] })), true),
            (node("Image", serde_json::json!({ "url": "file:///a.png" })), false),
            (node("Text", serde_json::json!({ "text": "Delete" })), false),
        ] {
            let mut tree = ViewTree::new();
            tree.reconcile(&button(label));
            let root = tree.root().unwrap();
            assert_eq!(takes_width(&tree, root), wide_label, "{root:?}");
        }
    }

    #[test]
    fn a_lazy_grid_takes_the_width_it_is_offered() {
        let mut tree = ViewTree::new();
        tree.reconcile(&wheel_luau::PaneNode { component: "LazyVGrid".into(), props: Default::default(), children: vec![] });
        assert!(takes_width(&tree, tree.root().unwrap()), "a grid as narrow as its items drops a column each redraw");
    }

    #[test]
    fn a_clip_shape_names_each_corner_or_none() {
        assert_eq!(corner_radii(&serde_json::json!({"cornerRadius": 4})), None);
        assert_eq!(corner_radii(&serde_json::json!({"topLeadingRadius": 10, "bottomTrailingRadius": 2})), Some([10., 0., 0., 2.]));
    }

    #[test]
    fn a_lazy_list_keeps_its_rows_by_id_and_splices_the_rest() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut l = LazyList { state: gpui::ListState::new(0, gpui::ListAlignment::Top, px(OVERDRAW)), ids: vec![], target: None, spacing: 0., env: Env { color: 0, size: 0., disabled: false, in_row: false, in_form: false, plain_fields: false, ideal: false, control: ControlSize::Regular, tint: None }, revision: None };
        l.sync(ids(&["a", "b", "c"]), (1, 0));
        assert_eq!(l.state.item_count(), 3);
        l.sync(ids(&["a", "x", "y", "c"]), (2, 0));
        assert_eq!((l.state.item_count(), l.ids.len()), (4, 4), "one row replaced by two in the middle");
        l.sync(ids(&["new", "a", "x", "y", "c"]), (3, 0));
        assert_eq!(l.state.item_count(), 5, "a row on top");
        l.sync(ids(&[]), (4, 0));
        assert_eq!(l.state.item_count(), 0);
    }

    #[test]
    fn a_file_url_is_a_path_on_wheelds_machine_and_a_web_url_is_not() {
        assert_eq!(file_url_path("file:///tmp/a%20b.png").as_deref(), Some("/tmp/a b.png"));
        assert_eq!(file_url_path("https://example.com/a.png"), None);
        assert_eq!(file_url_path("file://host/a.png"), None);
        assert_eq!(page_file("file:///tmp/a%20b.png"), Some((String::new(), "/tmp/a b.png".into())));
        assert_eq!(page_file("file://5f48/tmp/a%20b.png"), Some(("5f48".into(), "/tmp/a b.png".into())));
        assert_eq!(page_file("file:///"), Some((String::new(), "/".into())));
        assert_eq!(page_file("https://example.com/a.png"), None);
        assert_eq!(page_file("file://5f48"), None);
    }

    #[test]
    fn padding_reads_every_shape() {
        assert_eq!(padding(&serde_json::json!(4)), Some([4.; 4]));
        assert_eq!(padding(&serde_json::json!([2, 6])), Some([2., 6., 2., 6.]));
        assert_eq!(padding(&serde_json::json!([1, 2, 3, 4])), Some([1., 2., 3., 4.]));
        assert_eq!(padding(&serde_json::json!({"vertical": 8, "trailing": 12})), Some([8., 12., 8., 0.]));
        assert_eq!(padding(&serde_json::json!([1, 2, 3])), None);
    }

    #[test]
    fn colours_are_the_named_ones() {
        assert_eq!(pane_color("blue"), Some(0x0a84ffff));
        assert!(pane_color("controlBackground").is_some() && pane_color("brown").is_some());
        assert_eq!(pane_color("#1c1f26"), Some(0x1c1f26ff));
        assert_eq!(pane_color("rgba(255,255,255,0.6)"), Some(0xffffff99));
        assert_eq!(pane_color("#ff000080"), Some(0xff000080));
        assert_eq!(pane_color("fg"), None);
        assert_eq!(pane_color("#12"), None);
    }

    #[test]
    fn fonts_take_a_style_or_a_size() {
        assert_eq!(font_of(&serde_json::json!("headline")), Some((13., 700.)));
        assert_eq!(font_of(&serde_json::json!({"size": 18, "weight": "semibold"})), Some((18., 600.)));
        assert_eq!(font_of(&serde_json::json!({"style": "title", "weight": "bold"})), Some((22., 700.)));
        assert_eq!(font_of(&serde_json::json!({"weight": "bold"})), None);
    }

    #[test]
    fn links_need_a_scheme() {
        assert!(has_scheme("https://example.com") && has_scheme("mailto:a@b.c"));
        assert!(!has_scheme("example.com") && !has_scheme(":x") && !has_scheme("1a:b"));
    }

    /// The component and modifier names the gallery's tree uses, nodes inside properties included.
    fn gallery_names() -> (std::collections::BTreeSet<String>, std::collections::BTreeSet<String>) {
        use wheel_luau::{Host, Limits, PaneNode, PaneRuntime};
        fn walk(n: &PaneNode, comps: &mut std::collections::BTreeSet<String>, mods: &mut std::collections::BTreeSet<String>) {
            comps.insert(n.component.clone());
            for m in n.props.get("modifiers").and_then(Json::as_array).into_iter().flatten() {
                mods.extend(m.as_object().into_iter().flat_map(|m| m.keys().cloned()));
            }
            n.children.iter().for_each(|c| walk(c, comps, mods));
            n.props.values().for_each(|v| lift(v, comps, mods));
        }
        fn lift(v: &Json, comps: &mut std::collections::BTreeSet<String>, mods: &mut std::collections::BTreeSet<String>) {
            if let Some(n) = PaneNode::from_json(v.clone()) {
                return walk(&n, comps, mods);
            }
            match v {
                Json::Array(a) => a.iter().for_each(|x| lift(x, comps, mods)),
                Json::Object(o) => o.values().for_each(|x| lift(x, comps, mods)),
                _ => {}
            }
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../plugins/gallery/panes/gallery.luau");
        let source = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut rt = PaneRuntime::new(&source, Default::default(), "gallery", Limits::default(), Host::default()).unwrap();
        let (mut comps, mut mods) = Default::default();
        walk(&rt.view(&Json::Null).unwrap(), &mut comps, &mut mods);
        (comps, mods)
    }

    /// A drag's value carries SwiftUI's location, start location, translation and velocity; the speed is over 16 ms or more and zero after a rest.
    #[test]
    fn a_drag_value_is_swiftuis() {
        let at = |x: f32, y: f32| gpui::point(px(x), px(y));
        let mut p = super::Press::down(at(30., 40.), at(10., 10.));
        let t0 = p.sample.unwrap().1;
        p.track(at(30., 40.), t0 + std::time::Duration::from_millis(5));
        assert_eq!(p.velocity, (0., 0.), "under 16 ms is not sampled");
        p.track(at(80., 40.), t0 + std::time::Duration::from_millis(50));
        let v = p.value(at(30., 40.), at(80., 60.), at(10., 10.), t0 + std::time::Duration::from_millis(60));
        assert_eq!(v["startLocation"], serde_json::json!({"x": 20.0, "y": 30.0}));
        assert_eq!(v["location"], serde_json::json!({"x": 70.0, "y": 50.0}));
        assert_eq!(v["translation"], serde_json::json!({"width": 50.0, "height": 20.0}));
        assert!((v["velocity"]["width"].as_f64().unwrap() - 1000.).abs() < 1., "50 pt over 50 ms: {v}");
        let rested = p.value(at(30., 40.), at(80., 60.), at(10., 10.), t0 + std::time::Duration::from_millis(300));
        assert_eq!(rested["velocity"], serde_json::json!({"width": 0.0, "height": 0.0}), "a rest of over 100 ms stops it");
    }

    /// A pinch's steps add to the scale: two of +0.1 make 1.2, and 50 of +0.02 make 2.
    #[test]
    fn a_pinch_adds_its_steps() {
        assert!((super::magnified(super::magnified(1., 0.1), 0.1) - 1.2).abs() < 1e-6);
        assert!((0..50).fold(1., |m, _| super::magnified(m, 0.02)) - 2. < 1e-4);
        assert!((super::magnified(1., -0.5) - 0.5).abs() < 1e-6);
    }

    /// A gesture modifier is one gesture whose closures are action tables.
    #[test]
    fn a_gesture_reads_swiftui_arguments() {
        let g = |v: Json| super::gesture_of(&v).map(|(k, g)| (k.to_owned(), g.clone()));
        assert_eq!(g(serde_json::json!({"DragGesture": {"onEnded": {"type": "e"}}})).map(|g| g.0).as_deref(), Some("DragGesture"));
        assert!(g(serde_json::json!({"DragGesture": {}, "RotateGesture": {}})).is_none(), "two gestures in one modifier");
        let has = |v: Json| super::has_closure(&v, &["onChanged", "onEnded"]);
        assert!(has(serde_json::json!({"onChanged": {"type": "c"}})) && has(serde_json::json!({"onEnded": {"type": "e"}})));
        assert!(!has(serde_json::json!({"minimumDistance": 4})), "no closure");
        assert!(!has(serde_json::json!({"onChanged": {"type": "c"}, "onEnded": 3})), "a closure that is not an action");
    }

    /// Traits are SwiftUI's names, alone or in a list, and give the role of the first one VoiceOver announces.
    #[test]
    fn accessibility_traits_are_swiftuis() {
        let t = |v: Json| super::a11y_traits(&v).map(|t| t.into_iter().map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(t(serde_json::json!("isButton")), Some(vec!["isButton".to_owned()]));
        assert_eq!(t(serde_json::json!(["isHeader", "isSelected"])), Some(vec!["isHeader".to_owned(), "isSelected".to_owned()]));
        assert_eq!(t(serde_json::json!(["isButton", "isFancy"])), None, "a name SwiftUI lacks");
        assert_eq!(t(serde_json::json!(3)), None);
        assert_eq!(super::a11y_role(&["isButton", "isModal"]), Some(gpui::Role::Dialog));
        assert_eq!(super::a11y_role(&["isSelected", "playsSound"]), None, "no role in those");
    }

    /// A tap gesture reads SwiftUI's count (1 when absent) and refuses an argument SwiftUI has no overload for.
    #[test]
    fn a_tap_gesture_reads_swiftui_arguments() {
        let j = |v: Json| super::tap_count(&v, "action");
        assert_eq!(j(serde_json::json!({"action": {"type": "t"}})), Some(1));
        assert_eq!(j(serde_json::json!({"count": 2, "action": {"type": "t"}})), Some(2));
        assert_eq!(j(serde_json::json!({"count": 0, "action": {"type": "t"}})), None, "a count below 1");
        assert_eq!(j(serde_json::json!({"count": 2.0, "action": {"type": "t"}})), Some(2), "a whole count sent as a float");
        assert_eq!(j(serde_json::json!({"count": 1.5, "action": {"type": "t"}})), None, "a count that is not whole");
        assert_eq!(j(serde_json::json!({"count": 2})), None, "no action");
        assert!(super::taps(1, 1) && super::taps(3, 1), "a single tap takes every click of a quick run");
        assert!(!super::taps(1, 2) && super::taps(2, 2) && !super::taps(3, 2) && super::taps(4, 2), "a double tap takes the second and fourth");
    }

    /// A press moves its view only past SwiftUI's 10 pt, so a click that wobbles a few points stays a click.
    #[test]
    fn a_press_drags_only_past_ten_points() {
        assert!(!super::drag_started(gpui::point(px(3.), px(4.)), 10.), "5 pt is still a click");
        assert!(!super::drag_started(gpui::point(px(-7.), px(7.)), 10.), "9.9 pt is still a click");
        assert!(super::drag_started(gpui::point(px(6.), px(8.)), 10.), "10 pt starts the drag");
        assert!(super::drag_started(gpui::point(px(3.), px(4.)), 5.), "a minimumDistance of 5 starts at 5 pt");
    }

    /// The gallery shows every component and modifier this client draws, and names nothing else
    /// but what it means to show marked.
    #[test]
    fn the_gallery_shows_everything_the_client_draws() {
        // Drawn here and left off the gallery: AudioPlayer and Unsupported draw only the placeholder
        // for a component the client lacks.
        const NOT_SHOWN: &[&str] = &["AudioPlayer", "Unsupported"];
        // On the gallery and not drawn here: `frobnicate` shows the marker an unknown modifier draws.
        const MARKED: &[&str] = &["frobnicate"];
        let (comps, mods) = gallery_names();
        let unshown: Vec<&&str> = COMPONENTS.iter().filter(|c| !NOT_SHOWN.contains(c) && !comps.contains(**c)).collect();
        assert!(unshown.is_empty(), "the gallery shows no {unshown:?}");
        let unshown: Vec<&&str> = MODIFIERS.iter().filter(|m| !mods.contains(**m)).collect();
        assert!(unshown.is_empty(), "the gallery shows no {unshown:?} modifier");
        let unknown: Vec<&String> = comps.iter().filter(|c| !COMPONENTS.contains(&c.as_str()) && c.as_str() != "Nope").collect();
        assert!(unknown.is_empty(), "the gallery names {unknown:?}, which COMPONENTS does not list");
        let unknown: Vec<&String> = mods.iter().filter(|m| !MODIFIERS.contains(&m.as_str()) && !MARKED.contains(&m.as_str())).collect();
        assert!(unknown.is_empty(), "the gallery names modifiers {unknown:?}, which MODIFIERS does not list");
    }
}

/// How far past a lazy List's viewport its rows still lay out and paint, in points: a WebView row
/// counts as near the screen within a viewport of it (`plugin_embeds::near_body`).
const OVERDRAW: f32 = 800.;

/// A vertical List's GPUI list state, the row ids it holds and the `scrollTo` it last obeyed.
pub struct LazyList {
    pub state: gpui::ListState,
    pub ids: Vec<String>,
    pub target: Option<String>,
    /// The gap under every row but the last, and what the rows inherit, as the List last drew.
    pub spacing: f32,
    pub env: Env,
    /// The tree's revision and the count of settled images when the rows were last measured.
    pub revision: Option<(u64, usize)>,
}

impl LazyList {
    /// Rows `ids` for this draw, with `revision` the tree's revision and the count of settled
    /// images: the rows the last draw also held keep their place, the ones that came or went
    /// between them are spliced, and when either changed since, every row is measured again
    /// where it shows. A draw that changed neither (a scroll) measures again only the rows on
    /// screen, as the list always does. True when either changed.
    pub fn sync(&mut self, ids: Vec<String>, revision: (u64, usize)) -> bool {
        if ids != self.ids {
            let (old, new) = (self.ids.len(), ids.len());
            let head = self.ids.iter().zip(&ids).take_while(|(a, b)| a == b).count();
            let tail = self.ids[head..].iter().rev().zip(ids[head..].iter().rev()).take_while(|(a, b)| a == b).count();
            self.state.splice(head..old - tail, new - head - tail);
            self.ids = ids;
        }
        let written = self.revision.replace(revision) != Some(revision);
        if written {
            self.state.remeasure_items(0..self.ids.len());
        }
        written
    }
}

#[cfg(test)]
mod rounding_tests {
    use super::*;

    fn rounding(list: serde_json::Value) -> Option<[f32; 4]> {
        rounding_after(list.as_array().unwrap().iter().map(|m| m.as_object().unwrap()))
    }

    #[test]
    fn a_background_takes_the_corners_of_a_clip_with_the_same_bounds() {
        assert_eq!(rounding(serde_json::json!([{"clipShape": {"cornerRadius": 16}}])), Some([16.; 4]));
        assert_eq!(rounding(serde_json::json!([{"foregroundStyle": "black"}, {"clipShape": {"topLeadingRadius": 4}}])), Some([4., 0., 0., 0.]));
        assert_eq!(rounding(serde_json::json!([{"padding": 8}, {"clipShape": {"cornerRadius": 16}}])), None);
        assert_eq!(rounding(serde_json::json!([])), None);
    }
}

/// What a `draggable` node carries while it is dragged: the script's `payload` and the chip's text.
#[derive(Clone)]
struct Payload {
    value: Json,
    label: String,
}

/// The drag image of a `draggable`: a chip holding the lines of text of its `preview`, else its payload's `label`.
struct Ghost(Vec<String>);

impl gpui::Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let chip = div().px_2().py_1().rounded_md().bg(rgba(0x000000b3)).text_color(rgb(0xffffff)).text_size(px(12.)).flex().flex_col();
        if self.0.is_empty() {
            return chip.child("⠿".to_owned());
        }
        self.0.iter().fold(chip, |chip, line| chip.child(line.clone()))
    }
}

/// The text of every `Text` under `root`, in reading order: what the Mac's drag chip shows of a `preview` node.
fn preview_lines(tree: &ViewTree, root: &ViewNode) -> Vec<String> {
    let mut out = vec![];
    let mut pending = vec![root];
    while let Some(n) = pending.pop() {
        if n.component == "Text" {
            if let Some(t) = n.props.get("text").and_then(Json::as_str).filter(|t| !t.is_empty()) {
                out.push(t.to_owned());
            }
        }
        let mut kids: Vec<&ViewNode> = n.parts().into_iter().filter_map(|id| tree.node(id)).collect();
        kids.reverse();
        pending.extend(kids);
    }
    out
}

/// What an open panel filters by for a `fileImporter`'s `allowedContentTypes`: the type identifiers and file extensions the panel
/// takes. `movie`, `audio`, `image`, `text`, `pdf` and `data` name their identifiers; an identifier (it holds a dot) or an extension
/// stands for itself; `item`, no list or an empty one allows every file, which is an empty result.
pub fn picker_types(names: Option<&Json>) -> Vec<String> {
    let mut out = vec![];
    for name in names.and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str) {
        let one = match name {
            "item" => return vec![],
            "movie" => "public.movie",
            "audio" => "public.audio",
            "image" => "public.image",
            "text" => "public.text",
            "pdf" => "com.adobe.pdf",
            "data" => "public.data",
            other => other.trim_start_matches('.'),
        };
        if !one.is_empty() && !out.iter().any(|o| o == one) {
            out.push(one.to_string());
        }
    }
    out
}

#[cfg(test)]
mod picker_tests {
    use super::picker_types;
    use serde_json::json;

    #[test]
    fn names_become_the_identifiers_and_extensions_an_open_panel_takes() {
        assert_eq!(picker_types(Some(&json!(["movie", "audio", "wav", ".mp3", "public.mpeg-4", "movie"]))), ["public.movie", "public.audio", "wav", "mp3", "public.mpeg-4"]);
        assert_eq!(picker_types(Some(&json!(["movie", "item"]))), Vec::<String>::new());
        assert_eq!(picker_types(None), Vec::<String>::new());
    }
}
