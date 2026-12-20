//! What the page knows of its embeds without a platform: the key each goes under and the ZStack
//! layers drawn over them, which cut the native views under them.
use std::cell::Cell;
use std::rc::Rc;
use wheel_luau::tree::{ViewNode, ViewTree};

/// The key an embed's own terminal pane and agent body go under.
pub fn embed_key(host: &str, node: &str) -> String {
    format!("{host}#{node}")
}

/// A ZStack layer over the first: where it last drew and in which frame.
#[derive(Default)]
pub struct Overlay {
    pub bounds: Rc<Cell<[f32; 4]>>,
    /// The layer's `clipShape` corner radius: the cut under it has the same corners.
    pub radius: Rc<Cell<f32>>,
    pub drawn: Rc<Cell<Option<u64>>>,
}

/// The corner radius of `n`'s `clipShape`, in points; 0 when it has none.
pub fn layer_radius(n: &ViewNode) -> f32 {
    n.modifiers().filter_map(|m| m.get("clipShape")).find_map(|c| c.get("cornerRadius").and_then(serde_json::Value::as_f64)).unwrap_or(0.) as f32
}

/// The radius a native view standing in for `n` rounds itself to: a `clipShape` of its own bounds, before any
/// modifier that grows them. A native view has one radius, so uneven corners take the smallest and cut no more
/// than the page asked for.
pub fn embed_radius(n: &ViewNode) -> f32 {
    let clip = n.modifiers().take_while(|m| !["padding", "frame", "containerRelativeFrame"].iter().any(|k| m.contains_key(*k))).find_map(|m| m.get("clipShape"));
    let Some(clip) = clip else { return 0. };
    let at = |k: &str| clip.get(k).and_then(serde_json::Value::as_f64);
    let uneven = ["topLeadingRadius", "topTrailingRadius", "bottomLeadingRadius", "bottomTrailingRadius"].map(|k| at(k).unwrap_or(0.));
    at("cornerRadius").unwrap_or_else(|| uneven.into_iter().fold(f64::MAX, f64::min)) as f32
}

/// How far `n`'s own `offset` modifiers move it from its layout frame, in points.
pub fn layer_offset(n: &ViewNode) -> (f32, f32) {
    n.modifiers().filter_map(|m| m.get("offset")).fold((0., 0.), |(x, y), o| {
        let at = |k: &str| o.get(k).and_then(serde_json::Value::as_f64).unwrap_or(0.) as f32;
        (x + at("x"), y + at("y"))
    })
}

/// The ids of every ZStack layer drawn over another in `tree`.
pub fn overlay_layers(tree: &ViewTree) -> Vec<String> {
    tree.all().filter(|n| n.component == "ZStack").flat_map(|n| n.parts().into_iter().skip(1).map(str::to_owned).collect::<Vec<_>>()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_native_view_rounds_to_a_clip_of_its_own_bounds() {
        let radius = |mods: &str| {
            let mut pane = wheel_luau::pane::PluginPane::default();
            pane.load(&format!(r#"return {{ view = function() return ui.VideoStream{{ stream = "a.b", modifiers = {mods} }} end }}"#), Default::default(), "t.luau");
            pane.tree.all().find(|n| n.component == "VideoStream").map(embed_radius)
        };
        assert_eq!(radius("{ { clipShape = { cornerRadius = 24 } }, { padding = 8 } }"), Some(24.));
        assert_eq!(radius(r#"{ { background = "black" }, { clipShape = { cornerRadius = 24 } } }"#), Some(24.));
        assert_eq!(radius("{ { padding = 8 }, { clipShape = { cornerRadius = 24 } } }"), Some(0.));
        assert_eq!(radius("{ { clipShape = { topLeadingRadius = 24, topTrailingRadius = 24 } } }"), Some(0.));
    }

    #[test]
    fn a_layer_offset_moves_the_cut_it_makes() {
        let mut pane = wheel_luau::pane::PluginPane::default();
        pane.load(r#"return { view = function() return ui.ZStack{ ui.Text("back"), ui.Text{ text = "box", modifiers = { { offset = { x = 30, y = 12 } }, { offset = { x = 5 } } } } } end }"#, Default::default(), "t.luau");
        let ids = overlay_layers(&pane.tree);
        let n = pane.tree.node(&ids[0]).unwrap();
        assert_eq!(layer_offset(n), (35., 12.));
        let back = pane.tree.all().find(|n| n.string("text") == Some("back")).unwrap();
        assert_eq!(layer_offset(back), (0., 0.));
    }

    #[test]
    fn a_layer_cuts_with_the_corners_it_clips_to() {
        let mut pane = wheel_luau::pane::PluginPane::default();
        pane.load(r#"return { view = function() return ui.ZStack{ ui.Text("back"), ui.Text{ text = "box", modifiers = { { padding = 4 }, { clipShape = { cornerRadius = 10 } } } } } end }"#, Default::default(), "t.luau");
        let ids = overlay_layers(&pane.tree);
        assert_eq!(layer_radius(pane.tree.node(&ids[0]).unwrap()), 10.);
        let back = pane.tree.all().find(|n| n.string("text") == Some("back")).unwrap();
        assert_eq!(layer_radius(back), 0.);
    }
}
