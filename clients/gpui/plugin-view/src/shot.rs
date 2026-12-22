//! A plugin pane's page drawn headless with wgpu, with no window and no platform: the `shot` example
//! writes it as a PNG, and layout tests read where each node drew.

use crate::{Control, DrawActions, ImageState, PluginClient, PluginHost, PluginHosts, Scoped, Symbols};
use gpui::{AppContext, Context, HeadlessAppContext, IntoElement, ParentElement, PlatformHeadlessRenderer, Render, Styled, Window, div, px, rgb, size};
use gpui_component::Root;
use std::{path::Path, rc::Rc, sync::Arc};

const PANE: &str = "shot";

/// A client with no wheeld and no platform: it holds one page and draws it.
struct Shot {
    plugins: PluginHosts<()>,
    controls: Rc<Scoped<Control>>,
    symbols: Symbols,
    images: ImageState,
    size: (f32, f32),
    raised: Rc<std::cell::RefCell<Vec<wheel_luau::pane::Effect>>>,
}

impl PluginClient for Shot {
    type Native = ();

    fn plugins(&self) -> &PluginHosts<()> {
        &self.plugins
    }
    fn plugins_mut(&mut self) -> &mut PluginHosts<()> {
        &mut self.plugins
    }
    fn controls(&self) -> &Rc<Scoped<Control>> {
        &self.controls
    }
    fn symbols(&self) -> &Symbols {
        &self.symbols
    }
    fn images(&self) -> &ImageState {
        &self.images
    }
    fn drain_plugin(&mut self, pane: &str) {
        if let Some(host) = self.plugins.get_mut(pane) {
            self.raised.borrow_mut().extend(host.pane.take_effects());
        }
    }
    fn flush_plugin_copies(&mut self, _cx: &mut gpui::App) {}
    fn focus_pane(&mut self, _key: &str) {}
    fn keyboard_pane(&self) -> Option<&str> {
        None
    }
    fn log(&mut self, line: String) {
        eprintln!("{line}");
    }
    fn frames(&self) -> u64 {
        0
    }
    /// A check's picker: it records the ask as an `Action` named `pick-files`, as the Mac's open panel would be opened.
    fn plugin_pick_files(&mut self, pane: &str, id: &str, key: &str, multiple: bool, _types: Vec<String>, _cx: &mut Context<Self>) {
        let args = serde_json::json!({"pane": pane, "node": id, "key": key, "multiple": multiple});
        self.raised.borrow_mut().push(wheel_luau::pane::Effect::Action { name: "pick-files".into(), args });
    }
}

impl Render for Shot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.controls.enter(crate::scoped::SHELL);
        let (w, h) = self.size;
        div().size_full().bg(rgb(wheel_gpui_core::racks::PANE_BG)).children(self.plugin_element(PANE, w, h, window, cx))
    }
}

/// A host whose page is the tree `node`, as a script's `view` returning it would give.
pub fn host_of(node: &wheel_luau::PaneNode) -> PluginHost<()> {
    let mut host = PluginHost::default();
    host.pane.tree.reconcile(node);
    host
}

/// Draws `host`'s page `w` by `h` points in dark appearance, text in `font` where the page names none, and
/// writes the picture to `out` when given. Returns every node as it drew: its id and its bounds in points.
pub fn draw(host: PluginHost<()>, w: f32, h: f32, font: &str, out: Option<&Path>) -> Result<Vec<Control>, String> {
    run(host, w, h, font, out, None).map(|(drawn, _)| drawn)
}

/// Draws `host`'s page as [`draw`] does, then clicks the left button at `at`, in points from the
/// page's top left. Returns what the click raised: a Button's copy, a script's action.
pub fn click(host: PluginHost<()>, w: f32, h: f32, font: &str, at: (f32, f32)) -> Result<Vec<wheel_luau::pane::Effect>, String> {
    run(host, w, h, font, None, Some(at)).map(|(_, raised)| raised)
}

/// Draws `host`'s page as [`draw`] does and returns what drawing it raised: a presented `fileImporter` is a `pick-files` `Action`.
pub fn drawn_effects(host: PluginHost<()>, w: f32, h: f32, font: &str) -> Result<Vec<wheel_luau::pane::Effect>, String> {
    run(host, w, h, font, None, None).map(|(_, raised)| raised)
}

/// Draws `host`'s page as [`draw`] does, then drags with the left button from `from` to `to`, in points from the page's top left, in
/// several moves, and returns what that raised.
pub fn drag(host: PluginHost<()>, w: f32, h: f32, font: &str, from: (f32, f32), to: (f32, f32)) -> Result<Vec<wheel_luau::pane::Effect>, String> {
    run_with(host, w, h, font, None, vec![], Some((from, to))).map(|(_, raised)| raised)
}

fn run(host: PluginHost<()>, w: f32, h: f32, font: &str, out: Option<&Path>, at: Option<(f32, f32)>) -> Result<(Vec<Control>, Vec<wheel_luau::pane::Effect>), String> {
    run_with(host, w, h, font, out, at.into_iter().collect(), None)
}

fn run_with(host: PluginHost<()>, w: f32, h: f32, font: &str, out: Option<&Path>, clicks: Vec<(f32, f32)>, drag: Option<((f32, f32), (f32, f32))>) -> Result<(Vec<Control>, Vec<wheel_luau::pane::Effect>), String> {
    let mut cx = HeadlessAppContext::with_platform(Arc::new(gpui_wgpu::CosmicTextSystem::new(font)), Arc::new(()), || {
        match gpui_wgpu::WgpuHeadlessRenderer::new() {
            Ok(r) => Some(Box::new(r) as Box<dyn PlatformHeadlessRenderer>),
            Err(e) => {
                eprintln!("shot: no wgpu renderer: {e:#}");
                None
            }
        }
    });
    cx.update(|cx| {
        crate::init(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
    });
    let controls: Rc<Scoped<Control>> = Rc::default();
    let raised: Rc<std::cell::RefCell<Vec<wheel_luau::pane::Effect>>> = Rc::default();
    let shot = Shot { plugins: PluginHosts::default(), controls: controls.clone(), symbols: Default::default(), images: ImageState::default(), size: (w, h), raised: raised.clone() };
    let window = cx
        .open_window(size(px(w), px(h)), move |window, cx| {
            let mut shot = shot;
            shot.plugins.insert(PANE.to_owned(), host);
            let view = cx.new(|_| shot);
            cx.new(|cx| Root::new(view, window, cx))
        })
        .map_err(|e| format!("open the window: {e}"))?;
    // The first frame measures (a canvas's size, a list's rows); the second draws with what it measured.
    for _ in 0..2 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, _| window.refresh()).map_err(|e| format!("draw: {e}"))?;
    }
    cx.run_until_parked();
    if let Some(out) = out {
        let img = cx.capture_screenshot(window.into()).map_err(|e| format!("capture: {e}"))?;
        img.save(out).map_err(|e| format!("{}: {e}", out.display()))?;
        println!("{}: {}x{}", out.display(), img.width(), img.height());
    }
    let drawn = controls.borrow().iter().filter(|c| c.agent == PANE).cloned().collect();
    if let Some((from, to)) = drag {
        let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::default());
        let at = |p: (f32, f32)| gpui::point(px(p.0), px(p.1));
        let mut events = vec![
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at(from), pressed_button: None, modifiers }),
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: at(from), modifiers, click_count: 1, first_mouse: false }),
        ];
        for step in 1..=5 {
            let t = step as f32 / 5.;
            let p = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            events.push(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at(p), pressed_button: Some(button), modifiers }));
        }
        events.push(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position: at(to), modifiers, click_count: 1 }));
        for event in events {
            cx.update_window(window.into(), |_, window, cx| { window.dispatch_event(event, cx); }).map_err(|e| format!("drag: {e}"))?;
            cx.run_until_parked();
        }
    }
    for (x, y) in clicks {
        let position = gpui::point(px(x), px(y));
        let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::default());
        let events = [
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers }),
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }),
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position, modifiers, click_count: 1 }),
        ];
        for event in events {
            cx.update_window(window.into(), |_, window, cx| { window.dispatch_event(event, cx); }).map_err(|e| format!("click: {e}"))?;
            cx.run_until_parked();
        }
    }
    let raised = std::mem::take(&mut *raised.borrow_mut());
    Ok((drawn, raised))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const FILE: &str = "/picture.webp";

    fn answer(mime: &str, body: Vec<u8>) -> crate::Load {
        crate::images::loaded(FILE, Ok(wheel_proto::fetch::Reply { status: 200, path: Some(FILE.into()), mime: Some(mime.into()), etag: None, total: None, body }))
    }

    /// Draws `window` until some pixel is pure in `channel` (red, green, blue) and says whether it was within 5 s: GPUI
    /// times a picture's frames by the real clock.
    fn shows(cx: &mut HeadlessAppContext, window: gpui::WindowHandle<Shot>, channel: usize) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            cx.update_window(window.into(), |_, window, _| window.refresh()).unwrap();
            cx.run_until_parked();
            let drawn = cx.capture_screenshot(window.into()).unwrap();
            if drawn.pixels().any(|p| (0..3).all(|c| if c == channel { p[c] > 250 } else { p[c] < 5 })) {
                return true;
            }
        }
        false
    }

    /// An animated picture plays in a page, resizable or not, and a still one written over its file replaces it from the
    /// second frame, a frame the still one does not have.
    #[test]
    fn an_animated_picture_plays_and_a_still_one_takes_its_place() {
        if let Err(e) = gpui_wgpu::WgpuHeadlessRenderer::new() {
            return eprintln!("skipped: no wgpu renderer: {e:#}");
        }
        let mut green = vec![];
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255])).write_to(&mut std::io::Cursor::new(&mut green), image::ImageFormat::Png).unwrap();
        for resizable in [false, true] {
            let mut cx = HeadlessAppContext::with_platform(Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter")), Arc::new(()), || {
                Some(Box::new(gpui_wgpu::WgpuHeadlessRenderer::new().unwrap()) as Box<dyn PlatformHeadlessRenderer>)
            });
            cx.update(crate::init);
            let mut page = serde_json::json!({"component": "Image", "url": format!("file://{FILE}")});
            if resizable {
                page["modifiers"] = serde_json::json!([{"resizable": true}, {"frame": {"width": 20, "height": 20}}]);
            }
            let images = ImageState::default();
            let put = |images: &ImageState, load| images.loads.borrow_mut().insert((String::new(), FILE.to_owned()), load);
            put(&images, answer("image/webp", include_bytes!("testdata/two-frames.webp").to_vec()));
            let mut shot = Shot { plugins: PluginHosts::default(), controls: Rc::default(), symbols: Default::default(), images, size: (40., 40.), raised: Rc::default() };
            shot.plugins.insert(PANE.to_owned(), host_of(&wheel_luau::PaneNode::from_json(page).unwrap()));
            let window = cx
                .open_window(size(px(40.), px(40.)), move |window, cx| {
                    window.activate_window();
                    cx.new(|_| shot)
                })
                .unwrap();
            assert!(shows(&mut cx, window, 0), "resizable {resizable}: the first frame, red");
            assert!(shows(&mut cx, window, 2), "resizable {resizable}: the second frame, blue");
            window.update(&mut cx, |shot, _, _| put(&shot.images, answer("image/png", green.clone()))).unwrap();
            assert!(shows(&mut cx, window, 1), "resizable {resizable}: the still picture, green");
        }
    }
}
