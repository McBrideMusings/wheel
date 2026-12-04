//! A plugin pane's WheelUI tree drawn by GPUI (wheel-4d1o.2): Column, Row, Text, Divider, Button,
//! TextField, List, Icon, Image, Link, ProgressView, Card and their modifiers, with the defaults
//! WheelUI's `Basics.swift` and `Modifiers.swift` give them; `plugin_controls.rs` draws the rest.
//! A name neither draws draws nothing, as WheelUI's catalog does for a name it lacks.
use super::*;
use super::plugin::PluginHost;
use serde_json::{Map, Value as Json};
use wheel_luau::tree::{ViewNode, ViewTree, child_id, text as json_text};

/// SwiftUI's `.body` size on macOS, what a page with no `font` modifier reads in.
pub(super) const BODY: f32 = 13.;
/// Swift's `.secondary` and `.tertiary` label colours in the dark appearance.
pub(super) const SECONDARY: u32 = 0xffffff8c;
const TERTIARY: u32 = 0xffffff40;
pub(super) const ACCENT: u32 = 0x0a84ff;
/// The fill a lit hover highlight draws: `.primary` at 0.16.
const HIGHLIGHT: u32 = 0xffffff29;

/// Every component name this client draws, here and in `plugin_controls.rs`. The gallery
/// (`plugins/gallery/panes/gallery.luau`) shows each one; the test below holds the two together.
pub const COMPONENTS: &[&str] = &[
    "AgentChat", "Alert", "AudioPlayer", "Button", "Canvas", "Card", "Chart", "CheckBox", "ChoicePicker", "ColorPicker", "Column",
    "ConfirmationDialog", "DateTimeInput", "Divider", "Form", "Gauge", "Grid", "GridRow", "HSplitView", "Icon", "Image", "LabeledContent",
    "Link", "List", "Map", "Menu", "Modal", "NavigationSplitView", "NavigationStack", "PasteButton", "Popover", "ProgressView", "Row",
    "Section", "ShareLink", "Slider", "Stepper", "Table", "Tabs", "Terminal", "Text", "TextField", "Toolbar", "Unsupported", "VSplitView",
    "VideoStream", "ViewThatFits", "WebView", "ZStack",
];

/// Every modifier name `Draw::modifier` applies; any other draws the warning marker.
pub const MODIFIERS: &[&str] = &[
    "accessibilityLabel", "animation", "background", "clipShape", "disabled", "fixedSize", "font", "fontWeight", "foregroundStyle", "frame",
    "help", "hoverEffect", "layoutPriority", "lineLimit", "magnifyGesture", "monospacedDigit", "multilineTextAlignment", "offset", "onHover",
    "opacity", "overlay", "padding", "pointerStyle", "scaleEffect", "textCase", "textFieldStyle", "textSelection", "tint", "tracking", "truncationMode",
];

/// A colour name a modifier may give (`paneColor`, Modifiers.swift), as RGBA in the dark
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
        other => rgb(title::tint(Some(other))?),
    })
}

/// A weight name (`fontWeight` in Modifiers.swift); anything else is regular.
pub(super) fn weight(name: Option<&str>) -> FontWeight {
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

/// What a node's children inherit from it, as SwiftUI's environment carries it: the parts a GPUI
/// div cannot pass down itself.
#[derive(Clone, Copy)]
pub(super) struct Env {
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
}

/// One draw of one pane's tree.
pub(super) struct Draw<'a> {
    pub pane: &'a str,
    pub tree: &'a ViewTree,
    pub host: &'a PluginHost,
    pub controls: &'a Rc<crate::view::scoped::Scoped<Control>>,
    pub symbols: &'a title::Symbols,
    /// The width the page is drawn at: a Table drops its `wide` columns under 640 pt.
    pub width: f32,
    /// The images wheeld has sent: an Image of a file asks for its bytes here.
    pub images: &'a super::images::ImageState,
}

pub(super) fn el_id(pane: &str, id: &str, tag: &str) -> gpui::ElementId {
    gpui::ElementId::Name(format!("plugin-{pane}-{id}-{tag}").into())
}

/// Takes the width it is offered: along the row in a Row, across the column in a Column. A
/// stretch, not a percentage: a percentage of a parent its content sizes resolves to nothing.
pub(super) fn greedy(d: gpui::Div, env: Env) -> gpui::Div {
    if env.in_row { d.flex_1().min_w_0() } else { d.self_stretch().min_w_0() }
}

/// Takes the height left by its siblings in a column, or the row's height in a row: what a node
/// that fills (`ViewTree::fills`) does in its stack, as a VStack holding a List does.
pub(super) fn tall(d: gpui::Div, env: Env) -> gpui::Div {
    if env.in_row { d.self_stretch().min_h_0() } else { d.flex_1().min_h_0() }
}

/// Whether node `n` takes the width it is offered, as its SwiftUI view does: a Column holding a
/// child that does, a Card, a Canvas, an embed of a pane, a field, a horizontal Divider, a List, a bar, and a Row
/// holding a justify spacer.
fn takes_width(tree: &ViewTree, n: &ViewNode) -> bool {
    match n.component.as_str() {
        "Column" => n.parts().into_iter().filter_map(|id| tree.node(id)).any(|k| wide(tree, k)),
        "Card" | "Canvas" | "Image" | "Terminal" | "AgentChat" | "WebView" | "Map" | "VideoStream" | "TextField" | "List" | "ViewThatFits" | "Table" | "Form" | "Section" | "LabeledContent" | "Slider" | "Tabs" | "Chart" | "Toolbar" | "NavigationSplitView" | "NavigationStack" | "HSplitView" | "VSplitView" => true,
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
/// frame's (a `width` hugs, a `maxWidth` of infinity takes it), as `Draw::modify` folds them.
fn wide(tree: &ViewTree, n: &ViewNode) -> bool {
    n.modifiers().filter_map(|m| m.get("frame").and_then(Json::as_object)).fold(takes_width(tree, n), |w, d| {
        if d.get("maxWidth").and_then(Json::as_str) == Some("infinity") { true } else if d.contains_key("width") { false } else { w }
    })
}

impl Client {
    /// Previewed plugin pane `pane`'s tree drawn `w` × `h`, or None when it is not previewed.
    pub(super) fn plugin_element(&mut self, pane: &str, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.flush_plugin_copies(cx);
        self.sync_plugin_fields(pane, window, cx);
        self.commit_idle_dates(pane, cx);
        let w = self.plugins.get(pane)?.width.unwrap_or(w);
        self.sync_plugin_embeds(pane, w, cx);
        let host = self.plugins.get(pane)?;
        host.lit.borrow_mut().clear();
        host.drawn.set(w);
        host.viewport.set(h);
        host.drew.frames.set(host.drew.frames.get() + 1);
        let d = Draw { pane, tree: &host.pane.tree, host, controls: &self.controls, symbols: &self.symbols, width: w, images: &self.images };
        let env = Env { color: 0xffffffd9, size: BODY, disabled: false, in_row: false, in_form: false, plain_fields: false };
        let mut page = div().flex().flex_col().w(px(w)).text_size(px(BODY)).line_height(gpui::relative(1.23)).text_color(rgba(env.color));
        if let Some(error) = host.pane.error() {
            page = page.child(div().p_2().text_color(rgba(pane_color("red").unwrap())).child(error.to_owned()));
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
        Some(div().relative().w(px(w)).h(px(h)).child(body).children(d.overlays(cx)).into_any_element())
    }

    /// Gives each TextField of `pane`'s tree an input, and the script's value when it changed.
    fn sync_plugin_fields(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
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
            let host = self.plugins.get_mut(pane).unwrap();
            let input = match host.fields.get(&id) {
                Some((_, input, synced)) if *synced == value => continue,
                Some((_, input, _)) => input.clone(),
                None => {
                    let long = variant.as_deref() == Some("longText");
                    let masked = variant.as_deref() == Some("obscured");
                    let input = cx.new(|cx| InputState::new(window, cx).multi_line(long).masked(masked).placeholder(label));
                    let (pane, node) = (pane.to_owned(), id.clone());
                    cx.subscribe_in(&input, window, move |this: &mut Self, input, event: &InputEvent, _, cx| {
                        if let InputEvent::Change = event {
                            let text = input.read(cx).value().to_string();
                            if let Some((_, _, synced)) = this.plugins.get_mut(&pane).and_then(|h| h.fields.get_mut(&node)) {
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
            self.plugins.get_mut(pane).unwrap().fields.insert(id, (serial, input, value));
        }
    }
}

impl Draw<'_> {
    pub(super) fn kids<'n>(&'n self, ids: impl IntoIterator<Item = &'n str>) -> Vec<&'n ViewNode> {
        ids.into_iter().filter_map(|id| self.tree.node(id)).collect()
    }

    /// Node `n` with its modifiers, as WheelUI's `PaneNodeView` wraps it.
    pub(super) fn node(&self, n: &ViewNode, env: Env, cx: &mut Context<Client>) -> gpui::AnyElement {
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
                _ => {}
            }
        }
        // Inside the node's own wrapper, a column, a greedy piece stretches across; only the wrapper sits in the parent.
        let body = self.component(n, Env { in_row: false, ..inner }, Env { in_row: false, ..env }, cx);
        let (modified, wide, fills) = self.modify(n, body, env, cx);
        // A borderless Button lights up under the pointer unless a `hoverEffect` modifier says otherwise.
        let lit = n.component == "Button" && n.string("variant") == Some("borderless") && !n.modifiers().any(|m| m.contains_key("hoverEffect")) && !inner.disabled;
        let outer = |d: gpui::Div| {
            let d = if wide { greedy(d, env) } else { d };
            if fills { tall(d, env) } else { d }
        };
        let wrapped = outer(div().relative().flex().flex_col().items_start()).child(modified).child(recorded(self.pane, &n.id, self.controls));
        // A disabled node and everything in it ignores the pointer, as SwiftUI's `disabled` does.
        let wrapped = if inner.disabled && !env.disabled { wrapped.child(div().id(el_id(self.pane, &n.id, "disabled")).absolute().inset_0().occlude()) } else { wrapped };
        if lit { self.highlight(n, "hover", outer(div().flex().flex_col().items_start()), false, cx).child(wrapped).into_any_element() } else { wrapped.into_any_element() }
    }

    /// `d` as WheelUI's `HoverHighlight` draws node `n`'s hover: a rounded fill while the pointer
    /// is over it or a check holds one there (`hover_held`), never while `disabled`. Each lit node
    /// is noted in the host's `lit` for the check.
    fn highlight(&self, n: &ViewNode, tag: &str, d: gpui::Div, disabled: bool, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
        let lit = !disabled && (self.tree.hover_held.as_deref() == Some(n.id.as_str()) || self.host.hovered.contains(&n.id));
        if lit {
            self.host.lit.borrow_mut().insert(n.id.clone());
        }
        let (pane, id) = (self.pane.to_owned(), n.id.clone());
        d.id(el_id(self.pane, &n.id, tag)).rounded(px(6.)).when(lit, |d| d.bg(rgba(HIGHLIGHT))).when(!disabled, |d| d.hover(|s| s.bg(rgba(HIGHLIGHT))))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let Some(h) = this.plugins.get_mut(&pane) else { return };
                let changed = if *over { h.hovered.insert(id.clone()) } else { h.hovered.remove(&id) };
                if changed {
                    cx.notify();
                }
            }))
    }

    /// A `Text{markdown = true}`: its inline runs, as WheelUI reads them with
    /// `.inlineOnlyPreservingWhitespace`; a click on a link opens it.
    fn markdown_text(&self, n: &ViewNode, raw: &str) -> gpui::AnyElement {
        let t = crate::markdown::inline(raw);
        let highlights: Vec<_> = t.runs.iter().map(|r| (r.range.clone(), inline_style(&r.mark))).collect();
        let styled = StyledText::new(t.text.clone()).with_highlights(highlights);
        let links: Vec<(Range<usize>, String)> = t.runs.iter().filter_map(|r| Some((r.range.clone(), r.mark.link.clone().filter(|l| has_scheme(l))?))).collect();
        if links.is_empty() {
            return div().child(styled).into_any_element();
        }
        let (ranges, dests): (Vec<_>, Vec<_>) = links.into_iter().unzip();
        div().child(gpui::InteractiveText::new(el_id(self.pane, &n.id, "markdown"), styled).on_click(ranges, move |i, _, cx| cx.open_url(&dests[i])))
            .into_any_element()
    }

    /// The component itself, inside its modifiers: `inner` is what its children inherit and
    /// `outer` where it sits.
    fn component(&self, n: &ViewNode, inner: Env, outer: Env, cx: &mut Context<Client>) -> gpui::AnyElement {
        match n.component.as_str() {
            "Column" | "Row" => self.stack(n, inner, outer, cx),
            "Text" => {
                let raw = n.props.get("text").map(json_text).unwrap_or_default();
                if n.props.get("markdown").and_then(Json::as_bool) == Some(true) {
                    self.markdown_text(n, &raw)
                } else {
                    div().child(raw).into_any_element()
                }
            }
            "Divider" => {
                let line = div().bg(rgba(pane_color("separator").unwrap()));
                if n.string("axis") == Some("vertical") { line.w(px(1.)).h(px(18.)) } else { greedy(line.h(px(1.)), outer) }.into_any_element()
            }
            "Button" => self.button(n, inner, cx),
            "TextField" => {
                let field = match self.host.fields.get(&n.id) {
                    Some((_, input, _)) => Input::new(input).appearance(false).p_0().into_any_element(),
                    None => div().into_any_element(),
                };
                // SwiftUI's macOS field: a rounded bezel on the text background, unless a `textFieldStyle` of `plain` drops it.
                let boxed = div().child(field);
                let boxed = if inner.plain_fields { boxed } else { boxed.px(px(5.)).py(px(3.)).rounded(px(5.)).bg(rgba(pane_color("textBackground").unwrap())).border_1().border_color(rgba(0xffffff26)) };
                // A longText is a TextEditor, which takes the height it is offered, as a `frame` minHeight.
                let boxed = if n.string("variant") == Some("longText") && !outer.in_row { boxed.flex_1() } else { boxed };
                greedy(boxed, outer).into_any_element()
            }
            "List" => self.list(n, inner, outer, cx),
            "Terminal" | "AgentChat" | "WebView" | "Map" | "VideoStream" => self.embed(n, outer, cx),
            "Icon" => {
                let name = symbol_name(n.string("name").unwrap_or(""));
                title::symbol(self.symbols, name, inner.size, inner.color >> 8).unwrap_or_else(|| div().into_any_element())
            }
            "Image" => {
                // Its size and shape are the page's `frame` and `clipShape`.
                let Some(url) = n.string("url") else { return div().into_any_element() };
                let fit = if n.string("fit") == Some("cover") { gpui::ObjectFit::Cover } else { gpui::ObjectFit::Contain };
                let Some(path) = file_url_path(url) else {
                    return greedy(div().child(gpui::img(url.to_owned()).object_fit(fit).w_full()), outer).into_any_element();
                };
                // A file is on wheeld's machine, which may not be this one: wheeld sends its bytes.
                match self.images.page(&path) {
                    // The width offered, never past its own, and the height its shape gives that width.
                    super::images::Load::Loaded { image, width, height, .. } => greedy(div(), outer).child(
                        // Placed against the box, whose size is known by then: in flow, a percentage height of a box
                        // sized by its shape resolves to nothing, and an img with no size of its own takes its pixels'.
                        div().relative().w_full().max_w(px(width as f32)).aspect_ratio(width as f32 / height.max(1) as f32)
                            .child(gpui::img(gpui::ImageSource::Image(image)).object_fit(fit).absolute().inset_0().size_full()),
                    ).into_any_element(),
                    super::images::Load::Failed { error, .. } => div().text_color(rgba(SECONDARY)).child(format!("\u{1F5BC} {error}")).into_any_element(),
                    super::images::Load::Waiting => div().into_any_element(),
                }
            }
            "Link" => {
                let Some(dest) = n.string("destination").filter(|d| has_scheme(d)) else { return div().into_any_element() };
                let title = n.string("title").unwrap_or(dest).to_owned();
                let dest = dest.to_owned();
                div().id(el_id(self.pane, &n.id, "link")).cursor_pointer().text_color(rgb(ACCENT)).child(title)
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&dest))).into_any_element()
            }
            "ProgressView" => {
                let title = n.string("title").unwrap_or("").to_owned();
                let mut col = div().flex().flex_col().gap(px(4.));
                match n.number("value") {
                    Some(v) => {
                        let total = n.number("total").unwrap_or(1.);
                        let frac = if total > 0. { (v / total).clamp(0., 1.) as f32 } else { 0. };
                        if !title.is_empty() {
                            col = col.child(title);
                        }
                        let bar = div().h(px(6.)).rounded(px(3.)).bg(rgba(0xffffff1a)).child(div().h_full().rounded(px(3.)).bg(rgb(ACCENT)).w(gpui::relative(frac)));
                        greedy(col.child(bar), outer).into_any_element()
                    }
                    // hack: a still ring stands in for the spinning one until the cutover's motion pass (wheel-4d1o.7).
                    None => col.items_center().child(div().size(px(16.)).rounded_full().border_2().border_color(rgba(SECONDARY))).when(!title.is_empty(), |c| c.child(title)).into_any_element(),
                }
            }
            "Card" => {
                let first = n.parts().first().and_then(|id| self.tree.node(id));
                let mut card = div().p(px(10.)).rounded(px(6.)).bg(rgba(0xffffff0d)).border_1().border_color(rgba(0xffffff14));
                card = greedy(card, outer);
                if let Some(child) = first {
                    card = card.child(self.node(child, inner, cx));
                }
                card.into_any_element()
            }
            _ => self.control(n, inner, outer, cx).unwrap_or_else(|| div().into_any_element()),
        }
    }

    fn stack(&self, n: &ViewNode, inner: Env, outer: Env, cx: &mut Context<Client>) -> gpui::AnyElement {
        let row = n.component == "Row";
        let spacing = n.number("spacing").unwrap_or(8.) as f32;
        let justify = n.string("justify").unwrap_or("start");
        let align = n.string("align");
        let mut s = div().flex().gap(px(spacing));
        s = if row {
            match align { Some("start") => s.flex_row().items_start(), Some("end") => s.flex_row().items_end(), _ => s.flex_row().items_center() }
        } else {
            // A Column hugs its widest child unless a child takes the width, as a VStack does.
            let s = if takes_width(self.tree, n) { greedy(s.flex_col(), outer) } else { s.flex_col() };
            // ... and its content's height unless a child takes the height.
            let s = if self.tree.takes_height(n) { tall(s, outer) } else { s };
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

    fn button(&self, n: &ViewNode, inner: Env, cx: &mut Context<Client>) -> gpui::AnyElement {
        let label = n.parts().first().and_then(|id| self.tree.node(id)).map(|k| self.node(k, Env { in_row: false, ..inner }, cx));
        let copied = self.host.copied.get(&n.id).is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(1500));
        let mut b = div().id(el_id(self.pane, &n.id, "button")).relative().flex().flex_row().items_center().justify_center();
        b = match n.string("variant") {
            Some("primary") => b.px(px(8.)).py(px(3.)).rounded(px(5.)).bg(rgb(ACCENT)).text_color(rgb(0xffffff)),
            Some("borderless") => b.text_color(rgb(ACCENT)),
            _ => b.px(px(8.)).py(px(3.)).rounded(px(5.)).bg(rgba(0xffffff2e)),
        };
        if let Some(label) = label {
            b = b.child(div().when(copied, |d| d.opacity(0.)).child(label));
        }
        if copied && let Some(check) = title::symbol(self.symbols, "checkmark", inner.size, inner.color >> 8) {
            b = b.child(div().absolute().inset_0().flex().items_center().justify_center().child(check));
        }
        if inner.disabled {
            return b.opacity(0.4).into_any_element();
        }
        let (pane, id) = (self.pane.to_owned(), n.id.clone());
        b.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
            this.plugin_press(&pane, &id, cx);
            cx.notify();
        })).into_any_element()
    }

    fn list(&self, n: &ViewNode, inner: Env, outer: Env, cx: &mut Context<Client>) -> gpui::AnyElement {
        let horizontal = n.string("direction") == Some("horizontal");
        let spacing = n.number("spacing").unwrap_or(8.) as f32;
        let parts = n.parts();
        // `scrollTo` names a keyed child by its key, or a place among the parts from 1.
        let target = match n.props.get("scrollTo") {
            Some(Json::String(k)) => Some(child_id(&n.id, k)),
            Some(Json::Number(v)) => v.as_f64().and_then(|f| parts.get((f as usize).wrapping_sub(1))).map(|s| s.to_string()),
            _ => None,
        };
        let (handle, last) = self.host.scrolled.borrow().get(&n.id).cloned().unwrap_or_default();
        if target != last && let Some(ix) = target.as_ref().and_then(|t| parts.iter().position(|p| p == t)) {
            handle.scroll_to_top_of_item(ix);
        }
        let l = div().flex().gap(px(spacing));
        let l = if horizontal { greedy(l.flex_row().items_center(), outer) } else { tall(greedy(l.flex_col().items_start(), outer), outer) };
        let l = l.id(el_id(self.pane, &n.id, "list")).track_scroll(&handle);
        let mut l = if horizontal { l.overflow_x_scroll() } else { l.overflow_y_scroll() };
        for k in self.kids(parts) {
            l = l.child(self.node(k, Env { in_row: horizontal, ..inner }, cx));
        }
        // The next draw scrolls only when `scrollTo` changes, and keeps what the person scrolled.
        self.host.scrolled.borrow_mut().insert(n.id.clone(), (handle, target));
        l.into_any_element()
    }

    /// `body` inside node `n`'s modifiers, in their order: the first is innermost. Also whether the
    /// result takes the width it is offered: each wrapper passes its content's greed on, and a
    /// frame sets its own.
    fn modify(&self, n: &ViewNode, body: gpui::AnyElement, env: Env, cx: &mut Context<Client>) -> (gpui::AnyElement, bool, bool) {
        let mut el = body;
        let mut wide = takes_width(self.tree, n);
        let mut fills = self.tree.takes_height(n);
        for (i, m) in n.modifiers().enumerate() {
            let Some((name, arg)) = m.iter().next() else { continue };
            let (inner_wide, inner_fills) = (wide, fills);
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
            }
            el = match self.modifier(n, i, name, arg, el, env, inner_wide, inner_fills, cx) {
                Ok(e) => e,
                Err(e) => div().relative().when(wide, |d| greedy(d, Env { in_row: false, ..env })).when(fills, |d| tall(d, env)).child(e).child(div().absolute().top_0().right_0().text_size(px(10.)).text_color(rgba(pane_color("red").unwrap())).child(format!("⚠︎ {name}"))).into_any_element(),
            };
        }
        (el, wide, fills)
    }

    /// One modifier around `el`; Err gives `el` back when the name or its argument is unknown.
    #[allow(clippy::too_many_arguments)]
    fn modifier(&self, n: &ViewNode, i: usize, name: &str, arg: &Json, el: gpui::AnyElement, env: Env, wide: bool, fills: bool, cx: &mut Context<Client>) -> Result<gpui::AnyElement, gpui::AnyElement> {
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
            "background" => match color(arg) { Some(c) => wrap().bg(rgba(c)).child(el).into_any_element(), None => return Err(el) },
            "tint" => match color(arg) { Some(_) => el, None => return Err(el) },
            "textFieldStyle" => match arg.as_str() { Some("automatic" | "plain" | "roundedBorder") => el, _ => return Err(el) },
            "padding" => match padding(arg) {
                Some([t, r, b, l]) => wrap().pt(px(t)).pr(px(r)).pb(px(b)).pl(px(l)).child(el).into_any_element(),
                None => return Err(el),
            },
            "frame" => match arg.as_object() { Some(d) => frame(d, el, Env { in_row: false, ..env }, env.in_row, wide, fills), None => return Err(el) },
            "overlay" => match arg.get("stroke").and_then(color) {
                Some(c) => {
                    let r = arg.get("cornerRadius").and_then(Json::as_f64).unwrap_or(0.) as f32;
                    wrap().relative().child(el).child(div().absolute().inset_0().rounded(px(r)).border_1().border_color(rgba(c))).into_any_element()
                }
                None => return Err(el),
            },
            "clipShape" => match arg.get("cornerRadius").and_then(Json::as_f64) {
                Some(r) => wrap().rounded(px(r as f32)).overflow_hidden().child(el).into_any_element(),
                None => return Err(el),
            },
            "disabled" => if arg.as_bool() == Some(true) { wrap().opacity(0.4).child(el).into_any_element() } else { el },
            "opacity" => match arg.as_f64() { Some(o) => wrap().opacity(o as f32).child(el).into_any_element(), None => return Err(el) },
            "offset" => {
                let at = |k: &str| arg.get(k).and_then(Json::as_f64).unwrap_or(0.) as f32;
                wrap().relative().left(px(at("x"))).top(px(at("y"))).child(el).into_any_element()
            }
            "scaleEffect" => match scale_effect(arg) {
                Some((scale, anchor)) => Scaled { child: Some(wrap().child(el).into_any_element()), scale, anchor }.into_any_element(),
                None => return Err(el),
            },
            "magnifyGesture" if arg.is_object() => {
                let key = format!("{}#{i}", n.id);
                // The pinch shows at once; the script's answer takes over from it (`Magnify::shown`).
                let mods = n.props.get("modifiers").cloned().unwrap_or(Json::Null);
                let local = self.host.magnify.get(&key).map_or(1., |m| m.shown(&mods));
                let (pane, id) = (self.pane.to_owned(), n.id.clone());
                let on = cx.listener(move |this, e: &gpui::PinchEvent, _, cx| {
                    this.plugin_magnify(&pane, &id, i, e, &mods, cx);
                    cx.stop_propagation();
                    cx.notify();
                });
                let pinch = Pinchable { child: Some(wrap().child(el).into_any_element()), on: Rc::new(on) }.into_any_element();
                if local == 1. { pinch } else { Scaled { child: Some(pinch), scale: local, anchor: (0.5, 0.5) }.into_any_element() }
            }
            "lineLimit" => match arg.as_f64().filter(|f| *f >= 1.) { Some(l) => wrap().line_clamp(l as usize).text_ellipsis().child(el).into_any_element(), None => return Err(el) },
            "fixedSize" => wrap().flex_none().whitespace_nowrap().child(el).into_any_element(),
            "help" => match arg.as_str() {
                Some(t) => wrap().id(el_id(self.pane, &n.id, &format!("help{i}"))).child(el).tooltip(crate::tooltip::tip(t)).into_any_element(),
                None => return Err(el),
            },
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
            "pointerStyle" => match arg.as_str() { Some("link") => wrap().id(el_id(self.pane, &n.id, &format!("ptr{i}"))).cursor_pointer().child(el).into_any_element(), _ => return Err(el) },
            // What SwiftUI applies to text inside that this slice draws as it is; none marks.
            "monospacedDigit" | "truncationMode" | "multilineTextAlignment" | "textCase" | "textSelection" | "tracking" | "accessibilityLabel" | "layoutPriority" | "animation" => el,
            _ => return Err(el),
        })
    }
}

/// `scaleEffect`'s argument as a scale and its anchor (a unit point in the view): a number about the
/// centre, or `{scale, anchor}` with a SwiftUI `UnitPoint` name. None for anything else, which shows the marker.
fn scale_effect(arg: &Json) -> Option<(f32, (f32, f32))> {
    let (scale, anchor) = match arg {
        Json::Number(n) => (n.as_f64()?, "center"),
        Json::Object(d) => (d.get("scale")?.as_f64()?, d.get("anchor").map_or(Some("center"), Json::as_str)?),
        _ => return None,
    };
    let anchor = match anchor {
        "center" => (0.5, 0.5),
        "top" => (0.5, 0.),
        "bottom" => (0.5, 1.),
        "leading" => (0., 0.5),
        "trailing" => (1., 0.5),
        "topLeading" | "zero" => (0., 0.),
        "topTrailing" => (1., 0.),
        "bottomLeading" => (0., 1.),
        "bottomTrailing" => (1., 1.),
        _ => return None,
    };
    (scale.is_finite() && scale > 0.).then_some((scale as f32, anchor))
}

/// SwiftUI's `scaleEffect`: its child laid out as it is, and drawn (and hit) scaled about `anchor`.
struct Scaled {
    child: Option<gpui::AnyElement>,
    scale: f32,
    anchor: (f32, f32),
}

impl Scaled {
    fn origin(&self, b: gpui::Bounds<gpui::Pixels>) -> gpui::Point<gpui::Pixels> {
        gpui::point(b.origin.x + b.size.width * self.anchor.0, b.origin.y + b.size.height * self.anchor.1)
    }
}

impl gpui::IntoElement for Scaled {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for Scaled {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
        (self.child.as_mut().expect("laid out once").request_layout(window, cx), ())
    }
    fn prepaint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: gpui::Bounds<gpui::Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let (origin, scale) = (self.origin(bounds), self.scale);
        let child = self.child.as_mut().expect("laid out once");
        window.with_scale(origin, scale, |window| child.prepaint(window, cx));
    }
    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: gpui::Bounds<gpui::Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let (origin, scale) = (self.origin(bounds), self.scale);
        let child = self.child.as_mut().expect("laid out once");
        window.with_scale(origin, scale, |window| child.paint(window, cx));
    }
}

/// A view that takes a trackpad pinch anywhere over it, its children included (as a SwiftUI
/// `MagnifyGesture` on a container does), unless a child takes it first: a pinch reaches it as a
/// scroll does, through children that let scrolls by.
struct Pinchable {
    child: Option<gpui::AnyElement>,
    on: Rc<OnPinch>,
}

type OnPinch = dyn Fn(&gpui::PinchEvent, &mut Window, &mut App);

impl gpui::IntoElement for Pinchable {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for Pinchable {
    type RequestLayoutState = ();
    type PrepaintState = gpui::Hitbox;
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
        (self.child.as_mut().expect("laid out once").request_layout(window, cx), ())
    }
    fn prepaint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: gpui::Bounds<gpui::Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> gpui::Hitbox {
        // Inserted before the children's, so theirs sit over it and it never blocks them.
        let hitbox = window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal);
        self.child.as_mut().expect("laid out once").prepaint(window, cx);
        hitbox
    }
    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: gpui::Bounds<gpui::Pixels>, _: &mut (), hitbox: &mut gpui::Hitbox, window: &mut Window, cx: &mut App) {
        let (on, hitbox) = (self.on.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &gpui::PinchEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                on(e, window, cx);
            }
        });
        self.child.as_mut().expect("laid out once").paint(window, cx);
    }
}

/// One `magnifyGesture`'s pinch: how far it has magnified since it began, and how much of that the
/// script's view already shows. While a raise is unanswered no other change is raised, so the view
/// shows the pinch beyond the script's answer and never twice.
#[derive(Clone, Debug, Default)]
pub struct Magnify {
    /// The magnification since the pinch began (SwiftUI's `MagnifyGesture.Value.magnification`).
    now: f32,
    /// The magnification the last raise sent, and the view's modifiers when it was sent: a new list
    /// is the script's answer.
    raised: f32,
    under: Json,
    /// The magnification the script's view showed before the raise in flight.
    answered: f32,
    pending: bool,
    ended: bool,
}

impl Magnify {
    /// The scale the client draws over the script's view, the view's modifiers now being `mods`.
    pub fn shown(&self, mods: &Json) -> f32 {
        let answered = if self.pending && *mods != self.under { self.raised } else { self.answered };
        if self.ended && *mods != self.under { 1. } else { self.now / answered }
    }

    /// A pinch event: what to raise, if anything, as (magnification, ended).
    pub fn event(&mut self, phase: gpui::TouchPhase, delta: f32, mods: &Json) -> Option<(f32, bool)> {
        if matches!(phase, gpui::TouchPhase::Started) || self.ended || self.now == 0. {
            *self = Magnify { now: 1., raised: 1., answered: 1., under: mods.clone(), ..Default::default() };
        }
        if self.pending && *mods != self.under {
            self.answered = self.raised;
            self.pending = false;
        }
        self.now *= 1. + delta;
        let ended = matches!(phase, gpui::TouchPhase::Ended);
        if self.pending && !ended {
            return None;
        }
        self.ended = ended;
        self.raised = self.now;
        self.under = mods.clone();
        self.pending = true;
        Some((self.now, ended))
    }

    pub fn json(&self) -> Json {
        serde_json::json!({"magnification": self.now, "raised": self.raised, "answered": self.answered, "pending": self.pending, "ended": self.ended})
    }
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
fn frame(d: &Map<String, Json>, el: gpui::AnyElement, env: Env, in_row: bool, wide: bool, fills: bool) -> gpui::AnyElement {
    let len = |k: &str| d.get(k).and_then(|v| if v.as_str() == Some("infinity") { Some(f32::INFINITY) } else { v.as_f64().map(|f| f as f32) });
    let mut b = div().flex().flex_col();
    b = match d.get("alignment").and_then(Json::as_str) {
        Some("trailing") => b.items_end().justify_center(),
        Some("top") => b.items_center().justify_start(),
        Some("bottom") => b.items_center().justify_end(),
        Some("center") => b.items_center().justify_center(),
        _ => b.items_start().justify_center(),
    };
    if wide && len("width").is_none() { b = greedy(b, env) }
    if let Some(w) = len("width") { b = b.w(px(w)).flex_none() }
    if let Some(h) = len("height") { b = b.h(px(h)) }
    if let Some(w) = len("minWidth") { b = b.min_w(px(w)) }
    if let Some(h) = len("minHeight") { b = b.min_h(px(h)) }
    match len("maxWidth") {
        Some(w) if w.is_infinite() => b = greedy(b, env),
        Some(w) => b = greedy(b.max_w(px(w)), env),
        None => {}
    }
    match len("maxHeight") {
        Some(h) if h.is_infinite() => b = if in_row { b.h_full() } else { b.flex_1().min_h_0() },
        Some(h) => b = b.max_h(px(h)),
        // Content that takes the height passes it on when the frame sets none of its own.
        None if fills && len("height").is_none() => b = tall(b, Env { in_row, ..env }),
        None => {}
    }
    b.child(el).into_any_element()
}

/// The style a `Text{markdown = true}` gives an inline mark: a link in the accent colour and
/// underlined, inline code on a chip as the transcript draws it; the rest keeps the text's colour.
fn inline_style(mark: &crate::markdown::Mark) -> HighlightStyle {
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
        style.background_color = Some(rgb(crate::racks::CODE_CHIP_BG).into());
    }
    if mark.link.is_some() {
        style.color = Some(rgb(ACCENT).into());
        style.underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
    }
    style
}

/// The file a page's image `url` names on wheeld's machine: a `file://` URL's path, unescaped;
/// None for any other address.
fn file_url_path(url: &str) -> Option<String> {
    url.strip_prefix("file://").filter(|p| p.starts_with('/')).map(crate::chat_links::unescape)
}

/// Whether `s` starts with a URL scheme, so the system can open it.
fn has_scheme(s: &str) -> bool {
    s.split_once(':').is_some_and(|(scheme, rest)| !rest.is_empty() && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_url_is_a_path_on_wheelds_machine_and_a_web_url_is_not() {
        assert_eq!(file_url_path("file:///tmp/a%20b.png").as_deref(), Some("/tmp/a b.png"));
        assert_eq!(file_url_path("https://example.com/a.png"), None);
        assert_eq!(file_url_path("file://host/a.png"), None);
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
        assert_eq!(pane_color("#ff0000"), None);
        assert_eq!(pane_color("fg"), None);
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
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/gallery/panes/gallery.luau");
        let source = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut rt = PaneRuntime::new(&source, Default::default(), "gallery", Limits::default(), Host::default()).unwrap();
        let (mut comps, mut mods) = Default::default();
        walk(&rt.view(&Json::Null).unwrap(), &mut comps, &mut mods);
        (comps, mods)
    }

    /// The gallery shows every component and modifier this client draws, and names nothing else
    /// but what it means to show marked.
    #[test]
    fn the_gallery_shows_everything_the_client_draws() {
        // Drawn here and left off the gallery: AudioPlayer and Unsupported draw only the placeholder
        // for a component the client lacks.
        const NOT_SHOWN: &[&str] = &["AudioPlayer", "Unsupported"];
        // On the gallery and not drawn here: `frobnicate` shows the marker an unknown modifier
        // draws; dragGesture is WheelUI's alone until wheel-cmbu.20.11.
        const MARKED: &[&str] = &["frobnicate", "dragGesture"];
        let (comps, mods) = gallery_names();
        let unshown: Vec<&&str> = COMPONENTS.iter().filter(|c| !NOT_SHOWN.contains(c) && !comps.contains(**c)).collect();
        assert!(unshown.is_empty(), "the gallery shows no {unshown:?}");
        let unshown: Vec<&&str> = MODIFIERS.iter().filter(|m| !mods.contains(**m)).collect();
        assert!(unshown.is_empty(), "the gallery shows no {unshown:?} modifier");
        let unknown: Vec<&String> = comps.iter().filter(|c| !COMPONENTS.contains(&c.as_str())).collect();
        assert!(unknown.is_empty(), "the gallery names {unknown:?}, which COMPONENTS does not list");
        let unknown: Vec<&String> = mods.iter().filter(|m| !MODIFIERS.contains(&m.as_str()) && !MARKED.contains(&m.as_str())).collect();
        assert!(unknown.is_empty(), "the gallery names modifiers {unknown:?}, which MODIFIERS does not list");
    }

    #[test]
    fn scale_effect_reads_a_number_or_a_scale_and_a_unit_point() {
        assert_eq!(scale_effect(&serde_json::json!(0.5)), Some((0.5, (0.5, 0.5))));
        assert_eq!(scale_effect(&serde_json::json!({"scale": 2, "anchor": "topLeading"})), Some((2., (0., 0.))));
        assert_eq!(scale_effect(&serde_json::json!({"scale": 2, "anchor": "nowhere"})), None);
        assert_eq!(scale_effect(&serde_json::json!(0)), None);
        assert_eq!(scale_effect(&serde_json::json!("big")), None);
    }

    #[test]
    fn a_pinch_raises_while_unanswered_only_at_its_end_and_shows_beyond_the_answer() {
        use gpui::TouchPhase::{Ended, Moved, Started};
        let (a, b) = (serde_json::json!([{"scaleEffect": 1}]), serde_json::json!([{"scaleEffect": 1.1}]));
        let mut m = Magnify::default();
        assert_eq!(m.event(Started, 0.1, &a), Some((1.1, false)));
        // Unanswered: the next change is not raised, and the view shows the whole pinch itself.
        assert_eq!(m.event(Moved, 0.0, &a), None);
        assert!((m.shown(&a) - 1.1).abs() < 1e-6);
        // The script answered with 1.1: the client shows only what is beyond it, and raises again.
        assert!((m.shown(&b) - 1.).abs() < 1e-6);
        let r = m.event(Moved, 0.1, &b).unwrap();
        assert!((r.0 - 1.21).abs() < 1e-5 && !r.1);
        assert!((m.shown(&b) - 1.1).abs() < 1e-5);
        // The end is raised even while a change is unanswered, and once answered nothing is drawn over the view.
        let r = m.event(Ended, 0., &b).unwrap();
        assert!(r.1);
        assert_eq!(m.shown(&a), 1.);
        // A new pinch starts from 1.
        assert_eq!(m.event(Started, 0.5, &a), Some((1.5, false)));
    }

    struct Probe(Rc<RefCell<Vec<(f32, f32)>>>, f32);

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let hits = self.0.clone();
            let target = div().id("target").size_full().on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, _| {
                hits.borrow_mut().push((f32::from(e.position.x), f32::from(e.position.y)));
            });
            div().size_full().child(div().w(px(200.)).h(px(100.)).child(Scaled { child: Some(target.into_any_element()), scale: self.1, anchor: (0.5, 0.5) }))
        }
    }

    /// A press reaches a scaled view where it shows, in the view's own points, and misses where it
    /// would be unscaled.
    #[gpui::test]
    fn a_scaled_view_is_hit_where_it_shows(cx: &mut gpui::TestAppContext) {
        let hits = Rc::new(RefCell::new(vec![]));
        let window = cx.add_window({
            let hits = hits.clone();
            move |_, _| Probe(hits, 0.5)
        });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        // 200×100 at half size about its centre shows at (50, 25)–(150, 75).
        cx.simulate_click(gpui::point(px(10.), px(10.)), gpui::Modifiers::none());
        assert!(hits.borrow().is_empty(), "a press outside the scaled view hit it: {:?}", hits.borrow());
        cx.simulate_click(gpui::point(px(60.), px(30.)), gpui::Modifiers::none());
        assert_eq!(*hits.borrow(), vec![(20., 10.)]);
        cx.simulate_click(gpui::point(px(149.), px(74.)), gpui::Modifiers::none());
        assert_eq!(hits.borrow().len(), 2);
        cx.simulate_click(gpui::point(px(160.), px(80.)), gpui::Modifiers::none());
        assert_eq!(hits.borrow().len(), 2);
    }
}
