//! Draws one plugin pane's page headless and writes it as a PNG: no window, no display, the page
//! as the Mac client draws it in dark appearance, embeds as boxes naming their component.
//!
//! `shot <page> <width>x<height> <out.png> [--font <family>] [--tree <out.json>]`
//!
//! `<page>` is a pane script (`.luau`), run through wheel-luau as the client runs it, or the JSON
//! of the tree a script's `view` returned (`wheel_luau::PaneNode`). The page draws `<width>` wide
//! and `<height>` tall; `<family>` is the font text falls back to (DejaVu Sans when absent).
//! `--tree` writes the tree a script's `view` returns, which `shot` takes back as `<page>`.
//! Built only with the `shot` feature: `cargo run -p wheel-plugin-view --features shot --example shot`.
use gpui::{AppContext, Context, HeadlessAppContext, IntoElement, ParentElement, PlatformHeadlessRenderer, Render, Styled, Window, div, px, rgb, size};
use gpui_component::Root;
use std::{path::Path, rc::Rc, sync::Arc};
use wheel_plugin_view::{Control, DrawActions, ImageState, PluginClient, PluginHost, PluginHosts, Scoped, Symbols};

const PANE: &str = "shot";

/// A client with no wheeld and no platform: it holds one page and draws it.
struct Shot {
    plugins: PluginHosts<()>,
    controls: Rc<Scoped<Control>>,
    symbols: Symbols,
    images: ImageState,
    size: (f32, f32),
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
    fn drain_plugin(&mut self, _pane: &str) {}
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
}

impl Render for Shot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.controls.enter(wheel_plugin_view::scoped::SHELL);
        let (w, h) = self.size;
        div().size_full().bg(rgb(wheel_gpui_core::racks::BG_PANE)).children(self.plugin_element(PANE, w, h, window, cx))
    }
}

/// The host holding `page`: a script it runs, or a tree's JSON it takes as the script's view.
/// With `tree`, a script's view is also written there as JSON.
fn host(page: &Path, tree: Option<&str>) -> Result<PluginHost<()>, String> {
    let text = std::fs::read_to_string(page).map_err(|e| format!("{}: {e}", page.display()))?;
    let mut host = PluginHost::default();
    if page.extension().is_some_and(|x| x == "luau") {
        let chunk = page.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        host.pane.load(&text, Default::default(), &chunk);
        if let Some(e) = host.pane.error() {
            return Err(format!("{}: {e}", page.display()));
        }
        if let Some(out) = tree {
            let fail = |e: wheel_luau::Failure| format!("{}: {e:?}", page.display());
            let view = wheel_luau::PaneRuntime::new(&text, Default::default(), &chunk, Default::default(), Default::default()).map_err(fail)?.view(&serde_json::Value::Null).map_err(fail)?;
            let json = serde_json::to_string_pretty(&view.to_json()).map_err(|e| e.to_string())?;
            std::fs::write(out, json).map_err(|e| format!("{out}: {e}"))?;
            println!("{out}: the tree");
        }
    } else {
        let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", page.display()))?;
        let node = wheel_luau::PaneNode::from_json(json).ok_or_else(|| format!("{}: not a view tree", page.display()))?;
        host.pane.tree.reconcile(&node);
    }
    Ok(host)
}

/// `640x480` as its two numbers.
fn dims(s: &str) -> Option<(f32, f32)> {
    let (w, h) = s.split_once('x')?;
    Some((w.parse().ok().filter(|w: &f32| *w > 0.)?, h.parse().ok().filter(|h: &f32| *h > 0.)?))
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| match args.iter().position(|a| a == name) {
        Some(i) if i + 1 < args.len() => {
            let v = args.remove(i + 1);
            args.remove(i);
            Some(v)
        }
        _ => None,
    };
    let font = flag("--font").unwrap_or_else(|| "DejaVu Sans".to_owned());
    let tree = flag("--tree");
    let [page, wh, out] = args.as_slice() else {
        return Err("usage: shot <page.luau|tree.json> <width>x<height> <out.png> [--font <family>] [--tree <out.json>]".into());
    };
    let (w, h) = dims(wh).ok_or_else(|| format!("{wh}: not <width>x<height>"))?;
    let host = host(Path::new(page), tree.as_deref())?;

    let mut cx = HeadlessAppContext::with_platform(Arc::new(gpui_wgpu::CosmicTextSystem::new(&font)), Arc::new(()), || {
        match gpui_wgpu::WgpuHeadlessRenderer::new() {
            Ok(r) => Some(Box::new(r) as Box<dyn PlatformHeadlessRenderer>),
            Err(e) => {
                eprintln!("shot: no wgpu renderer: {e:#}");
                None
            }
        }
    });
    cx.update(|cx| {
        wheel_plugin_view::init(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
    });
    let shot = Shot { plugins: PluginHosts::default(), controls: Rc::default(), symbols: Default::default(), images: ImageState::default(), size: (w, h) };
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
    let img = cx.capture_screenshot(window.into()).map_err(|e| format!("capture: {e}"))?;
    img.save(out).map_err(|e| format!("{out}: {e}"))?;
    println!("{out}: {}x{}", img.width(), img.height());
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("shot: {e}");
        std::process::exit(1);
    }
}
