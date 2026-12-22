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

/// Escape, or opening another Popover, closes every open Popover of the pane and leaves a presented Modal sheet open.
#[test]
fn closing_popovers_keeps_a_modal() {
    let pop = |k: &str| json!({"component": "Popover", "key": k, "children": [{"component": "Text", "text": "t"}, {"component": "Text", "text": "c"}]});
    let page = json!({"component": "Column", "children": [pop("a"), pop("b"),
        {"component": "Modal", "key": "m", "children": [{"component": "Text", "text": "sheet"}]}]});
    let mut host = shot::host_of(&wheel_luau::PaneNode::from_json(page).expect("a view tree"));
    host.open.extend(["root/=a".to_owned(), "root/=b".to_owned(), "root/=m".to_owned()]);
    assert!(wheel_plugin_view::host::close_popovers(&mut host));
    assert_eq!(host.open.iter().collect::<Vec<_>>(), vec!["root/=m"]);
    assert!(!wheel_plugin_view::host::close_popovers(&mut host), "nothing left to close");
}

/// Four borderless Buttons in an 800 pt Row, each framed maxWidth infinity under its outline, as a row of stat cards is:
/// each takes an equal share, (800 - 3 × 8) / 4 = 194 wide, so its outline spans the share. The hover highlight a
/// borderless Button gets wraps the Button and must pass the width on, not hug the Button's label.
#[test]
fn a_wide_borderless_button_fills_its_share_of_a_row() {
    let cards: Vec<_> = (1..=4)
        .map(|i| {
            json!({"component": "Button", "key": format!("card{i}"), "variant": "borderless", "action": {"type": "x"},
                "child": {"component": "Text", "text": format!("{i}")},
                "modifiers": [{"padding": 8}, {"frame": {"maxWidth": "infinity", "alignment": "leading"}}, {"overlay": {"stroke": "separator", "cornerRadius": 8}}]})
        })
        .collect();
    let page = json!({"component": "Row", "spacing": 8, "children": cards, "modifiers": [{"frame": {"maxWidth": "infinity"}}]});
    let node = wheel_luau::PaneNode::from_json(page).expect("a view tree");
    let drawn = shot::draw(shot::host_of(&node), 800., 200., "DejaVu Sans", None).expect("drawn");
    let widths: Vec<f32> = (1..=4)
        .map(|i| {
            let id = format!("root/=card{i}");
            let c = drawn.iter().rfind(|c| c.id == id).unwrap_or_else(|| panic!("{id} was not drawn"));
            f32::from(c.bounds.size.width)
        })
        .collect();
    assert!(widths.iter().all(|w| (w - 194.).abs() < 1.), "cards are {widths:?} wide, not 194");
}

/// A borderless Button takes a click anywhere its hover lights: in the corner of its padding and frame,
/// far from its label, as well as on the label. A click beside it takes nothing.
#[test]
fn a_borderless_button_takes_a_click_across_its_padding_and_frame() {
    let button = json!({"component": "Button", "key": "b", "variant": "borderless", "action": {"copy": {"text": "hit"}},
        "child": {"component": "Text", "text": "i"},
        "modifiers": [{"padding": 12}, {"frame": {"width": 120, "height": 60, "alignment": "center"}}]});
    let page = json!({"component": "Column", "align": "start", "children": [button], "modifiers": [{"padding": 20}]});
    let node = wheel_luau::PaneNode::from_json(page).expect("a view tree");
    let drawn = shot::draw(shot::host_of(&node), 400., 200., "DejaVu Sans", None).expect("drawn");
    let b = drawn.iter().rfind(|c| c.id == "root/=b").expect("root/=b was not drawn").bounds;
    let (x, y, w, h) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
    assert!((w - 120.).abs() < 1. && (h - 60.).abs() < 1., "the button is {w}x{h}, not 120x60");
    let copied = |at| match shot::click(shot::host_of(&node), 400., 200., "DejaVu Sans", at).expect("clicked").as_slice() {
        [wheel_luau::pane::Effect::Copy(t)] => Some(t.clone()),
        [] => None,
        other => panic!("a click raised {} effects", other.len()),
    };
    assert_eq!(copied((x + 3., y + 3.)), Some("hit".into()), "a click in the frame's corner missed");
    assert_eq!(copied((x + w / 2., y + h / 2.)), Some("hit".into()), "a click on the label missed");
    assert_eq!(copied((x + w + 40., y + h / 2.)), None, "a click beside the button took it");
}

/// `safeAreaInset` on the page's root pins its content to the foot of a 400 x 300 pane and the page ends above it; the Mac
/// has no device inset, so `ignoresSafeArea` on the bar's background changes nothing, and neither draws a warning mark.
#[test]
fn a_safe_area_inset_bar_sits_at_the_foot_of_the_pane() {
    let bar = json!({"component": "Row", "key": "bar", "children": [{"component": "Text", "text": "bar"}],
        "modifiers": [{"padding": 10}, {"frame": {"maxWidth": "infinity"}}, {"background": "gray"}, {"ignoresSafeArea": {"edges": ["bottom"]}}]});
    let page = json!({"component": "Column", "key": "page", "children": [{"component": "Text", "key": "body", "text": "body"}],
        "modifiers": [{"safeAreaInset": {"edge": "bottom", "content": bar}}]});
    let node = wheel_luau::PaneNode::from_json(page).expect("a view tree");
    let drawn = shot::draw(shot::host_of(&node), 400., 300., "DejaVu Sans", None).expect("drawn");
    let find = |suffix: &str| drawn.iter().rfind(|c| c.id.ends_with(suffix)).unwrap_or_else(|| panic!("{suffix} was not drawn")).bounds;
    let (bar, body) = (find("safeAreaInset.content"), find("=body"));
    let foot = f32::from(bar.origin.y + bar.size.height);
    assert!((foot - 300.).abs() < 1., "the bar ends at {foot}, not at the pane's foot 300");
    assert!(f32::from(body.origin.y + body.size.height) <= f32::from(bar.origin.y) + 0.5, "the page's content runs under the bar");
    assert!(!drawn.iter().any(|c| c.id.contains("⚠︎")), "a warning mark drew");
}

/// A `fileImporter` whose `presented` is true opens the picker once however many frames draw it, with the key path of its action and
/// whether several files may be picked; one that is not presented opens nothing.
#[test]
fn a_presented_file_importer_opens_the_picker_once() {
    let page = |presented: bool| {
        let node = json!({"component": "Button", "key": "b", "child": {"component": "Text", "text": "Choose"}, "action": {"type": "open"},
            "modifiers": [{"fileImporter": {"presented": presented, "allowsMultipleSelection": true, "action": {"type": "picked"}}}]});
        wheel_luau::PaneNode::from_json(node).expect("a view tree")
    };
    let asks = |presented| shot::drawn_effects(shot::host_of(&page(presented)), 300., 100., "DejaVu Sans").expect("drawn");
    match asks(true).as_slice() {
        [wheel_luau::pane::Effect::Action { name, args }] => {
            assert_eq!(name, "pick-files");
            assert_eq!(args["key"], "modifiers.0.fileImporter.action");
            assert_eq!(args["multiple"], true);
        }
        other => panic!("{} asks, not one", other.len()),
    }
    assert!(asks(false).is_empty());
}

/// A `draggable` dropped on a `dropDestination {for = "payload"}` raises the target's `isTargeted` as the drag enters and its `action`,
/// with the payload and the place in the target, when it is released there; released anywhere else it raises nothing.
#[test]
fn a_dragged_payload_reaches_the_drop_destination() {
    const SCRIPT: &str = r#"
        return {
            update = function(state, msg) wheel.action("seen", msg) end,
            view = function()
                return ui.Row{ spacing = 20, align = "start",
                    ui.Column{ key = "tile", modifiers = { { frame = { width = 80, height = 40 } }, { draggable = { payload = { item = 3, label = "clip" } } } }, ui.Text{ text = "tile" } },
                    ui.Column{ key = "target", modifiers = { { frame = { width = 120, height = 80 } },
                        { dropDestination = { ["for"] = "payload", action = { type = "dropped" }, isTargeted = { type = "over" } } } }, ui.Text{ text = "target" } } }
            end,
        }
    "#;
    let host = || {
        let mut host = wheel_plugin_view::PluginHost::<()>::default();
        host.pane.load(SCRIPT, Default::default(), "pane");
        host
    };
    let drawn = shot::draw(host(), 400., 200., "DejaVu Sans", None).expect("drawn");
    let centre = |id: &str| {
        let b = drawn.iter().rfind(|c| c.id == id).unwrap_or_else(|| panic!("{id} was not drawn")).bounds;
        (f32::from(b.origin.x + b.size.width / 2.), f32::from(b.origin.y + b.size.height / 2.), b)
    };
    let (tile, target) = (centre("root/=tile"), centre("root/=target"));
    let seen = |to: (f32, f32)| shot::drag(host(), 400., 200., "DejaVu Sans", (tile.0, tile.1), to).expect("dragged").into_iter().filter_map(|e| match e {
        wheel_luau::pane::Effect::Action { name, args } if name == "seen" => Some(args),
        _ => None,
    }).collect::<Vec<_>>();
    let over = seen((target.0, target.1));
    let mut kinds: Vec<_> = over.iter().map(|a| (a["type"].as_str().unwrap_or("").to_owned(), a["targeted"].as_bool())).collect();
    // "over" repeats as the payload's place in the target changes.
    kinds.dedup_by(|a, b| a == b && a.1 == Some(true));
    assert_eq!(kinds, vec![("over".into(), Some(true)), ("over".into(), Some(false)), ("dropped".into(), None)], "{over:?}");
    let drop = over.last().expect("a drop");
    assert_eq!(drop["payload"]["item"].as_f64(), Some(3.));
    let (x, y) = (drop["x"].as_f64().unwrap() as f32, drop["y"].as_f64().unwrap() as f32);
    assert!((x - 60.).abs() < 2. && (y - 40.).abs() < 2., "the drop was at {x}, {y} in the 120x80 target, not its centre");
    assert!(seen((tile.0, 190.)).is_empty(), "a release outside any target raised something");
}

/// Columns side by side, each holding a List, as a sidebar beside its detail: in a Row and in an HSplitView each List takes
/// the height left in a 400 pt pane, not only the height of the text beside it.
#[test]
fn lists_side_by_side_take_the_panes_height() {
    let list = |key: &str| json!({"component": "List", "key": key, "children": (1..=40).map(|i| json!({"component": "Text", "key": format!("{key}{i}"), "text": format!("row {i}")})).collect::<Vec<_>>()});
    for across in ["Row", "HSplitView"] {
        let side = json!({"component": "Column", "key": "side", "modifiers": [{"frame": {"width": 190, "maxHeight": "infinity"}}, {"overlay": {"stroke": "separator"}}], "children": [list("folders")]});
        let detail = json!({"component": "Column", "key": "detail", "modifiers": [{"frame": {"maxWidth": "infinity", "maxHeight": "infinity"}}, {"padding": 4}, {"background": "gray"}],
            "children": [{"component": "Text", "text": "heading"}, list("songs")]});
        let page = json!({"component": "Column", "modifiers": [{"frame": {"maxWidth": "infinity", "maxHeight": "infinity"}}],
            "children": [{"component": across, "key": "split", "spacing": 0, "align": "start", "children": [side, detail]}, {"component": "Text", "key": "foot", "text": "foot"}]});
        let node = wheel_luau::PaneNode::from_json(page).expect("a view tree");
        let drawn = shot::draw(shot::host_of(&node), 700., 400., "DejaVu Sans", None).expect("drawn");
        let find = |suffix: &str| drawn.iter().rfind(|c| c.id.ends_with(suffix)).unwrap_or_else(|| panic!("{across}: {suffix} was not drawn")).bounds;
        let foot = f32::from(find("=foot").origin.y);
        for name in ["=folders", "=songs"] {
            let b = find(name);
            let end = f32::from(b.origin.y + b.size.height);
            assert!(f32::from(b.size.height) > 300. && end <= foot + 0.5, "{across}: {name} is {:?} tall and ends at {end}, the foot is at {foot}", b.size.height);
        }
    }
}
