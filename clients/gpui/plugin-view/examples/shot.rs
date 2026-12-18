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
use std::path::Path;
use wheel_plugin_view::PluginHost;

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

    wheel_plugin_view::shot::draw(host, w, h, &font, Some(Path::new(out)))?;
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("shot: {e}");
        std::process::exit(1);
    }
}
