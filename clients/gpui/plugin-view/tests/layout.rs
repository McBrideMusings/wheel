//! Pages drawn by GPUI headless (`wheel_plugin_view::shot`), read back by where each node drew.

use serde_json::json;
use wheel_plugin_view::shot;

/// A media viewer's thumbnail strip, wider than its 520 pt page: each cell a borderless Button around an outlined
/// ZStack around a card framed 160 wide. Each card keeps its width and the List scrolls, so the cells' texts start
/// 166 pt apart (160 and the 6 pt spacing), never squeezed together to fit.
#[test]
fn a_horizontal_lists_parts_keep_their_width() {
    let cells: Vec<_> = (1..=8)
        .map(|i| {
            let card = json!({"component": "Column", "align": "start", "modifiers": [{"padding": 6}, {"frame": {"width": 160, "alignment": "topLeading"}}],
                "children": [{"component": "Text", "key": "label", "text": format!("cell {i} with a name long enough to wrap")}]});
            json!({"component": "Button", "key": format!("cell{i}"), "variant": "borderless", "action": {"type": "x"},
                "child": {"component": "ZStack", "modifiers": [{"overlay": {"stroke": "separator", "cornerRadius": 8, "lineWidth": 1}}], "children": [card]}})
        })
        .collect();
    let page = json!({"component": "List", "direction": "horizontal", "spacing": 6, "children": cells});
    let node = wheel_luau::PaneNode::from_json(page).expect("a view tree");
    let drawn = shot::draw(shot::host_of(&node), 520., 200., "DejaVu Sans", None).expect("drawn");
    let lefts: Vec<f32> = (1..=3)
        .map(|i| {
            // Each frame records its nodes again: the last is where the page settled.
            let id = format!("root/=cell{i}@child/Column0/=label");
            let c = drawn.iter().rfind(|c| c.id == id).unwrap_or_else(|| panic!("{id} was not drawn"));
            f32::from(c.bounds.origin.x)
        })
        .collect();
    let steps: Vec<f32> = lefts.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(steps.iter().all(|s| (s - 166.).abs() < 1.), "cells start {steps:?} apart, not 166");
}
