//! The sidebar's edge in a test window: the press, the moves and the release go through GPUI's own hit-testing.
use super::composer_tests::rig;
use gpui::{Modifiers, MouseButton, TestAppContext, point, px};

#[gpui::test]
fn dragging_the_edge_sets_the_sidebar_width(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, cx| {
        c.session_id = Some("n1".into());
        c.set_sidebar(true);
        cx.notify();
    }).unwrap();
    rig.cx.run_until_parked();
    // Both halves of the grab strip: inside the sidebar and past its edge.
    for (from, to) in [(-2., 400.), (2., 300.)] {
        rig.cx.update(|window, cx| window.draw(cx).clear());
        let width = rig.window.update(&mut rig.cx, |c, _, _| c.win.sidebar_width).unwrap();
        let at = point(px(width + from), px(200.));
        rig.cx.simulate_mouse_move(at, None, Modifiers::default());
        rig.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        rig.cx.update(|window, cx| window.draw(cx).clear());
        rig.cx.simulate_mouse_move(point(px(to), px(200.)), Some(MouseButton::Left), Modifiers::default());
        rig.cx.simulate_mouse_up(point(px(to), px(200.)), MouseButton::Left, Modifiers::default());
        assert_eq!(rig.window.update(&mut rig.cx, |c, _, _| c.win.sidebar_width).unwrap(), to);
    }
    // A release GPUI never saw: the next move with no button held ends the drag.
    rig.cx.update(|window, cx| window.draw(cx).clear());
    let at = point(px(300.), px(200.));
    rig.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    rig.cx.update(|window, cx| window.draw(cx).clear());
    rig.cx.simulate_mouse_move(point(px(450.), px(200.)), None, Modifiers::default());
    assert_eq!(rig.window.update(&mut rig.cx, |c, _, _| c.win.sidebar_width).unwrap(), 300.);
}

#[gpui::test]
fn a_narrow_sidebar_folds_its_buttons_and_the_filter_takes_typing(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (more, filter) = rig.window.update(&mut rig.cx, |c, _, cx| {
        c.session_id = Some("n1".into());
        c.set_sidebar(true);
        c.win.sidebar_width = crate::sidebar::MIN_WIDTH;
        cx.notify();
        let r = c.sidebar_rect();
        (crate::sidebar::top(r, false).more, crate::sidebar::foot(r, false).filter)
    }).unwrap();
    rig.cx.run_until_parked();
    let click = |rig: &mut super::composer_tests::Rig, x: f32, y: f32| {
        rig.cx.update(|window, cx| window.draw(cx).clear());
        rig.cx.simulate_mouse_down(point(px(x), px(y)), MouseButton::Left, Modifiers::default());
        rig.cx.simulate_mouse_up(point(px(x), px(y)), MouseButton::Left, Modifiers::default());
        rig.cx.run_until_parked();
    };
    click(&mut rig, more.x + 10., more.y + 10.);
    assert!(rig.window.update(&mut rig.cx, |c, _, _| c.sidebar_more).unwrap(), "••• opens its menu");
    click(&mut rig, 100., 300.);
    assert!(!rig.window.update(&mut rig.cx, |c, _, _| c.sidebar_more).unwrap(), "a press away closes it");
    click(&mut rig, filter.x + 10., filter.y + 10.);
    rig.cx.update(|window, cx| window.draw(cx).clear());
    rig.cx.simulate_keystrokes("z q");
    rig.cx.run_until_parked();
    let held = rig.window.update(&mut rig.cx, |c, _, _| c.win.sidebar_filter.clone()).unwrap().expect("the filter is open");
    assert_eq!((held.query.as_str(), held.typing), ("zq", true));
    let taken = rig.window.update(&mut rig.cx, |c, _, _| (c.sidebar_key("up", false), c.sidebar_key("tab", false), c.sidebar_key("k", true))).unwrap();
    assert_eq!(taken, (true, true, false), "the field keeps Up and Tab and lets chords through");
    assert!(rig.window.update(&mut rig.cx, |c, _, _| c.drop_window((0., 0.)).lists.is_empty()).unwrap(), "a filtered list takes no insert");
    click(&mut rig, 600., 300.);
    assert!(!rig.window.update(&mut rig.cx, |c, _, _| c.win.sidebar_filter.as_ref().unwrap().typing).unwrap(), "a press in the grid takes the keyboard back");
    click(&mut rig, filter.x + 30., filter.y + 10.);
    rig.cx.update(|window, cx| window.draw(cx).clear());
    rig.cx.simulate_keystrokes("escape");
    rig.cx.run_until_parked();
    assert!(rig.window.update(&mut rig.cx, |c, _, _| c.win.sidebar_filter.is_none()).unwrap(), "Escape closes it");
}
