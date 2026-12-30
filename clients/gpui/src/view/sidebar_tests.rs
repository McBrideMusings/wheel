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
        (crate::sidebar::top(r).more, crate::sidebar::foot(r, false).filter)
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

#[gpui::test]
fn dragging_a_session_heading_reorders_it_on_the_machine_that_holds_it(cx: &mut TestAppContext) {
    use crate::directory::{Ask, Group};
    let mut rig = rig(cx);
    let endpoint = crate::daemon::Endpoint::new("ws://127.0.0.1:2/ws", &std::env::temp_dir().join(format!("wheel-composer-test-{}/token", std::process::id()))).unwrap();
    crate::directory::clear();
    let away = Group { key: "b".into(), id: "b".into(), name: "dev".into(), color: None, platform: String::new(), icon: String::new(), up: true, restart: Default::default(), asked: None, update: None, failed: false, unpaired: false, behind: None, source: String::new(),
        sessions: vec![("b1".into(), "projects".into()), ("b2".into(), "game".into())], tabs: vec![("b1".into(), vec![]), ("b2".into(), vec![])] };
    crate::directory::seed(away, endpoint, vec![]);
    let mut asked = crate::directory::capture_asks();
    rig.window.update(&mut rig.cx, |c, _, cx| {
        c.sessions = ["n1", "n2"].map(|id| crate::layout::Session { id: id.into(), name: id.into(), spaces: vec![] }).into();
        c.session_id = Some("n1".into());
        c.set_sidebar(true);
        cx.notify();
    }).unwrap();
    rig.cx.run_until_parked();
    // The second heading of a host, dragged above its first.
    let drag = |rig: &mut super::composer_tests::Rig, host: &str| {
        rig.cx.update(|window, cx| window.draw(cx).clear());
        let labels: Vec<_> = rig.window.update(&mut rig.cx, |c, _, _| c.sidebar_layout().labels.into_iter().filter(|l| l.host == host).map(|l| l.rect).collect()).unwrap();
        let (from, to) = (point(px(labels[1].x + 30.), px(labels[1].y + labels[1].h / 2.)), point(px(labels[0].x + 30.), px(labels[0].y + 2.)));
        rig.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        rig.cx.update(|window, cx| window.draw(cx).clear());
        rig.cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        rig.cx.update(|window, cx| window.draw(cx).clear());
        rig.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        rig.cx.run_until_parked();
    };
    let here = rig.window.update(&mut rig.cx, |c, _, _| c.server().to_owned()).unwrap();
    drag(&mut rig, &here);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let sent: Vec<String> = rig.sent.try_iter().filter(|m| m.contains("session_reorder")).collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains(r#""session":"n2""#) && sent[0].contains(r#""index":0"#), "{sent:?}");
    // Let go over the grid: nothing moves.
    rig.cx.update(|window, cx| window.draw(cx).clear());
    let label = rig.window.update(&mut rig.cx, |c, _, _| c.sidebar_layout().labels.into_iter().find(|l| l.host == "b").unwrap().rect).unwrap();
    rig.cx.simulate_mouse_down(point(px(label.x + 30.), px(label.y + label.h / 2.)), MouseButton::Left, Modifiers::default());
    rig.cx.update(|window, cx| window.draw(cx).clear());
    rig.cx.simulate_mouse_move(point(px(600.), px(label.y)), Some(MouseButton::Left), Modifiers::default());
    rig.cx.simulate_mouse_up(point(px(600.), px(label.y)), MouseButton::Left, Modifiers::default());
    rig.cx.run_until_parked();
    assert!(asked.try_recv().is_err(), "a release outside the sidebar moves nothing");
    drag(&mut rig, "b");
    let ask = asked.try_recv().expect("the other machine is asked");
    assert!(matches!(ask, Ask::Reorder { ref server, ref session, index: 0 } if server == "b" && session == "b2"), "not the reorder of b2");
    crate::directory::clear();
}

#[gpui::test]
fn closing_the_last_session_keeps_the_sidebar(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, cx| {
        c.session_id = None;
        c.sessions.clear();
        c.spaces = Default::default();
        c.set_sidebar(true);
        cx.notify();
    }).unwrap();
    rig.cx.run_until_parked();
    rig.cx.update(|window, cx| window.draw(cx).clear());
    // The edge strip is drawn with the sidebar: dragging it resizes only when both are there.
    let width = rig.window.update(&mut rig.cx, |c, _, _| c.win.sidebar_width).unwrap();
    rig.cx.simulate_mouse_down(point(px(width), px(200.)), MouseButton::Left, Modifiers::default());
    rig.cx.update(|window, cx| window.draw(cx).clear());
    rig.cx.simulate_mouse_move(point(px(400.), px(200.)), Some(MouseButton::Left), Modifiers::default());
    rig.cx.simulate_mouse_up(point(px(400.), px(200.)), MouseButton::Left, Modifiers::default());
    assert_eq!(rig.window.update(&mut rig.cx, |c, _, _| c.win.sidebar_width).unwrap(), 400.);
}

#[gpui::test]
fn the_title_row_says_no_session_once_wheeld_has_answered(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| {
        c.sessions.clear();
        c.session_id = None;
        c.spaces = Default::default();
        let pill = |c: &super::Client| c.header_chips().into_iter().find(|chip| chip.hit == crate::header::Hit::Host).unwrap().label;
        assert_eq!(pill(c), "No session");
        c.awaiting_layout = true;
        assert_eq!(pill(c), "waiting for wheeld");
    }).unwrap();
}

#[gpui::test]
fn a_session_preferred_before_it_is_listed_shows_once_it_is(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| {
        let session = |id: &str| wheel_gpui_core::layout::Session { id: id.into(), name: id.into(), spaces: vec![] };
        c.sessions = vec![session("n1")];
        c.session_id = Some("n1".into());
        c.prefer_session("n2");
        assert_eq!(c.session_id.as_deref(), Some("n1"));
        c.sessions.push(session("n2"));
        c.show_made_session();
        assert_eq!(c.session_id.as_deref(), Some("n2"));
    }).unwrap();
}
