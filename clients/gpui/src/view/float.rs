//! The two windows a space drag draws outside every Wheel window (SpaceDrag.swift): the chip
//! naming the dragged space, which follows the pointer across every window and the desktop
//! (DragChipWindow), and over the desktop the preview card of the space it will open in a little
//! window (DesktopDropOverlay, SpaceCardView). Each is one app-wide window, opened on first use
//! and kept, deaf to the pointer; `appkit::window::float` places, shows and hides it.
use crate::{appkit::window, layout::Rect, sidebar};
use gpui::{App, AppContext as _, Bounds, Context, FontWeight, IntoElement, ParentElement as _, Render, Styled as _, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, px, rgb, size};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use serde_json::{Value, json};
use objc2::rc::Retained;
use objc2_app_kit::NSView;
use std::{cell::RefCell, ffi::c_void};

const CHIP_BG: u32 = crate::racks::SURFACE_CONTROL;
const CARD_BG: u32 = crate::racks::SURFACE_SHEET;
const CARD_BORDER: u32 = crate::racks::LINE_HAIRLINE;
const PANE_BG: u32 = crate::racks::SURFACE_CONTROL;
/// The chip's widest; a longer name is cut.
const CHIP_MAX_W: f32 = 240.0;
const CHIP_H: f32 = 28.0;
/// The card's name row and the inset round its grid.
const CARD_HEADER: f32 = 28.0;
const CARD_INSET: f32 = 8.0;

/// What the drag wants drawn outside its windows now.
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    Nothing,
    /// The chip naming `name`, beside the pointer at `at` (screen points, top left origin).
    Chip { name: String, at: (f32, f32) },
    /// The preview card of `name`, whose panes sit at `panes` inside the card's grid, centred on `at`.
    Card { name: String, panes: Vec<Rect>, at: (f32, f32) },
}

/// The grid inside the card, where `Want::Card`'s pane rectangles are laid.
pub fn card_grid() -> Rect {
    Rect { x: 0., y: 0., w: sidebar::CARD_W - 2. * CARD_INSET, h: sidebar::CARD_H - CARD_HEADER - 1. - 2. * CARD_INSET }
}

pub struct FloatView {
    content: Want,
}
impl Render for FloatView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.content {
            Want::Chip { name, .. } => div().size_full().child(
                div().max_w(px(CHIP_MAX_W)).h(px(CHIP_H)).px(px(10.)).flex().items_center().rounded_md().bg(rgb(CHIP_BG)).border_1().border_color(rgb(CARD_BORDER))
                    .text_sm().text_color(rgb(crate::racks::TEXT_PRIMARY)).whitespace_nowrap().overflow_hidden().child(name.clone()),
            ),
            Want::Card { name, panes, .. } => {
                let grid = card_grid();
                let mut cells = div().relative().w(px(grid.w)).h(px(grid.h));
                for r in panes {
                    cells = cells.child(div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).rounded_sm().bg(rgb(PANE_BG)).border_1().border_color(rgb(CARD_BORDER)));
                }
                div().size_full().rounded(px(10.)).bg(rgb(CARD_BG)).border_1().border_color(rgb(CARD_BORDER)).flex().flex_col().overflow_hidden()
                    .child(div().h(px(CARD_HEADER)).px(px(10.)).flex().items_center().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(rgb(crate::racks::TEXT_PRIMARY)).whitespace_nowrap().overflow_hidden().child(name.clone()))
                    .child(div().h(px(1.)).bg(rgb(CARD_BORDER)))
                    .child(div().p(px(CARD_INSET)).child(cells))
            }
            Want::Nothing => div(),
        }
    }
}

/// One floating window, its content view, and what it was last asked to do.
pub struct Float {
    pub handle: WindowHandle<FloatView>,
    /// Retained: a window closed under the drag leaves a view with no window, which every call skips.
    view: Retained<NSView>,
    pub shown: bool,
    pub frame: Option<Rect>,
    pub text: String,
}

#[derive(Default)]
struct Floats {
    chip: Option<Float>,
    card: Option<Float>,
    /// What was last applied, and by which window's drag.
    want: Option<(String, Want)>,
}

thread_local! {
    static FLOATS: RefCell<Floats> = RefCell::default();
}

/// The window `owner`'s drag wants `want` drawn: the change is applied after the caller's update,
/// since opening or drawing a window inside another window's update cannot reach the app. A
/// `Nothing` from a window that does not own what is drawn changes nothing.
pub fn set(owner: &str, want: Want, hidden: bool, cx: &mut App) {
    let changed = FLOATS.with(|f| {
        let mut f = f.borrow_mut();
        let same = match &f.want {
            Some((o, w)) => (o == owner && *w == want) || (o != owner && want == Want::Nothing),
            None => want == Want::Nothing,
        };
        if !same {
            f.want = (want != Want::Nothing).then(|| (owner.to_owned(), want.clone()));
        }
        !same
    });
    if changed {
        cx.defer(move |cx| apply(want, hidden, cx));
    }
}

/// The window `owner` closed: what its drag drew outside its windows goes with it.
pub fn release(owner: &str) {
    let owned = FLOATS.with(|f| {
        let mut f = f.borrow_mut();
        let owned = f.want.as_ref().is_some_and(|(o, _)| o == owner);
        if owned {
            f.want = None;
        }
        owned
    });
    if owned {
        hide(|f| &mut f.chip, true);
        hide(|f| &mut f.card, true);
    }
}

fn apply(want: Want, hidden: bool, cx: &mut App) {
    let (chip, card) = match &want {
        Want::Nothing => (None, None),
        Want::Chip { at, .. } => (Some(*at), None),
        Want::Card { at, .. } => (None, Some(*at)),
    };
    if chip.is_none() {
        hide(|f| &mut f.chip, hidden);
    }
    if card.is_none() {
        hide(|f| &mut f.card, hidden);
    }
    let name = match &want {
        Want::Chip { name, .. } | Want::Card { name, .. } => name.clone(),
        Want::Nothing => return,
    };
    let is_card = card.is_some();
    let Some((handle, view, was_shown)) = ensure(is_card, cx) else {
        // The next move asks again.
        FLOATS.with(|f| f.borrow_mut().want = None);
        eprintln!("wheel-gpui: space drag: the {} window did not open", if is_card { "card" } else { "chip" });
        return;
    };
    // The chip is as wide as its name, up to its widest.
    let Ok(width) = handle.update(cx, |view, window, cx| {
        view.content = want.clone();
        cx.notify();
        if is_card {
            return sidebar::CARD_W;
        }
        let style = window.text_style();
        let shaped = window.text_system().shape_line(name.clone().into(), px(14.), &[style.to_run(name.len())], None);
        (f32::from(shaped.width) + 22.).min(CHIP_MAX_W)
    }) else {
        FLOATS.with(|f| f.borrow_mut().want = None);
        return;
    };
    let frame = match (chip, card) {
        (Some((x, y)), _) => {
            let visible = window::screen_at([f64::from(x), f64::from(y)]).map(|[x, y, w, h]| Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32 }).unwrap_or(Rect { x: f32::MIN / 4., y: f32::MIN / 4., w: f32::MAX / 2., h: f32::MAX / 2. });
            let (ox, oy) = sidebar::chip_origin(x, y, (width, CHIP_H), visible);
            Rect { x: ox, y: oy, w: width, h: CHIP_H }
        }
        (_, Some((x, y))) => sidebar::card_frame(x, y),
        _ => return,
    };
    let still = crate::appkit::motion::on(cx);
    window::float(ptr(&view), window::Float { frame: [frame.x, frame.y, frame.w, frame.h].map(f64::from), show: true, card: is_card, grow: is_card && !was_shown, still, hidden });
    FLOATS.with(|f| {
        let mut f = f.borrow_mut();
        if let Some(float) = if is_card { f.card.as_mut() } else { f.chip.as_mut() } {
            float.shown = true;
            float.frame = Some(frame);
            float.text = name;
        }
    });
}

fn ptr(view: &Retained<NSView>) -> *mut c_void {
    Retained::as_ptr(view).cast_mut().cast()
}

fn hide(slot: impl Fn(&mut Floats) -> &mut Option<Float>, hidden: bool) {
    FLOATS.with(|f| {
        let mut f = f.borrow_mut();
        if let Some(float) = slot(&mut f).as_mut().filter(|fl| fl.shown) {
            let r = float.frame.unwrap_or(Rect { x: 0., y: 0., w: 1., h: 1. });
            window::float(ptr(&float.view), window::Float { frame: [r.x, r.y, r.w, r.h].map(f64::from), show: false, card: false, grow: false, still: true, hidden });
            float.shown = false;
        }
    });
}

/// The chip's or the card's window, opened the first time it is wanted; whether it was showing.
fn ensure(card: bool, cx: &mut App) -> Option<(WindowHandle<FloatView>, Retained<NSView>, bool)> {
    let held = FLOATS.with(|f| {
        let f = f.borrow();
        let slot = if card { &f.card } else { &f.chip };
        slot.as_ref().map(|fl| (fl.handle, fl.view.clone(), fl.shown))
    });
    // A window something else closed (the check closes every window) opens again.
    match held {
        Some((handle, _, _)) if handle.update(cx, |_, _, _| ()).is_ok() => return held,
        Some(_) => FLOATS.with(|f| {
            let mut f = f.borrow_mut();
            if card { f.card = None } else { f.chip = None }
        }),
        None => {}
    }
    let (w, h) = if card { (sidebar::CARD_W, sidebar::CARD_H) } else { (CHIP_MAX_W, CHIP_H) };
    let bounds = Bounds { origin: point(px(0.), px(0.)), size: size(px(w), px(h)) };
    let handle = cx.open_window(
        WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), kind: WindowKind::PopUp, titlebar: None, focus: false, show: false, is_movable: false, window_background: WindowBackgroundAppearance::Transparent, ..Default::default() },
        |_, cx| cx.new(|_| FloatView { content: Want::Nothing }),
    ).ok()?;
    let view = handle.update(cx, |_, window, _| -> Option<Retained<NSView>> {
        let RawWindowHandle::AppKit(raw) = window.window_handle().ok()?.as_raw() else { return None };
        // SAFETY: the window's content view, which GPUI keeps while the window is open.
        unsafe { Retained::retain(raw.ns_view.as_ptr().cast::<NSView>()) }
    }).ok()??;
    FLOATS.with(|f| {
        let mut f = f.borrow_mut();
        let float = Float { handle, view: view.clone(), shown: false, frame: None, text: String::new() };
        if card { f.card = Some(float) } else { f.chip = Some(float) }
    });
    Some((handle, view, false))
}

/// The chip and the card as last asked, each with its window's frame as AppKit measures it,
/// for the check.
pub fn state() -> Value {
    FLOATS.with(|f| {
        let f = f.borrow();
        let one = |fl: &Option<Float>| fl.as_ref().map(|fl| json!({
            "shown": fl.shown, "asked": fl.frame.map(|r| [r.x, r.y, r.w, r.h]), "text": fl.text,
            "frame": window::frame(ptr(&fl.view)).map(|p| p.frame),
        }));
        json!({"chip": one(&f.chip), "card": one(&f.card)})
    })
}

/// The card's window, to draw it for a picture.
pub fn card_window() -> Option<gpui::AnyWindowHandle> {
    FLOATS.with(|f| f.borrow().card.as_ref().map(|fl| fl.handle.into()))
}
