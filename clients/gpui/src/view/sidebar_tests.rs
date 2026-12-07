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
        let width = rig.window.update(&mut rig.cx, |c, _, _| c.sidebar_width).unwrap();
        let at = point(px(width + from), px(200.));
        rig.cx.simulate_mouse_move(at, None, Modifiers::default());
        rig.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        rig.cx.update(|window, cx| window.draw(cx).clear());
        rig.cx.simulate_mouse_move(point(px(to), px(200.)), Some(MouseButton::Left), Modifiers::default());
        rig.cx.simulate_mouse_up(point(px(to), px(200.)), MouseButton::Left, Modifiers::default());
        assert_eq!(rig.window.update(&mut rig.cx, |c, _, _| c.sidebar_width).unwrap(), to);
    }
    // A release GPUI never saw: the next move with no button held ends the drag.
    rig.cx.update(|window, cx| window.draw(cx).clear());
    let at = point(px(300.), px(200.));
    rig.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    rig.cx.update(|window, cx| window.draw(cx).clear());
    rig.cx.simulate_mouse_move(point(px(450.), px(200.)), None, Modifiers::default());
    assert_eq!(rig.window.update(&mut rig.cx, |c, _, _| c.sidebar_width).unwrap(), 300.);
}
