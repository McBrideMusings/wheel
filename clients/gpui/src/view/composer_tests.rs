//! The composer's text input in a real window: keys go through GPUI's own dispatch, so the
//! client's key hook, the input's bindings and the platform text input all take part.
use super::*;
use crate::layout::{Leaf, Space, Tree};
use gpui::{TestAppContext, VisualTestContext};
use std::sync::mpsc;

pub(super) struct Rig {
    pub(super) cx: VisualTestContext,
    pub(super) window: ClientWindow,
    pub(super) sent: mpsc::Receiver<String>,
}

pub(super) fn leaf(id: &str, kind: &str, agent: Option<&str>) -> Leaf {
    Leaf { id: id.into(), kind: kind.into(), label: id.into(), term: None, url: None, scope: None, agent: agent.map(str::to_owned), harness: agent.map(|_| "claude".to_owned()), name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None }
}

/// The one space the rig shows, holding `root`.
pub(super) fn space(root: Tree) -> Vec<Space> {
    vec![Space { id: "s1".into(), name: "s1".into(), dirs: Default::default(), root, status: None, popped: vec![], backgrounded: vec![], frames: Default::default(), muted: false }]
}

/// A client window over a space holding one agent pane, focused, as wheeld left it connected.
pub(super) fn rig(cx: &mut TestAppContext) -> Rig {
    let dir = std::env::temp_dir().join(format!("wheel-composer-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("token"), "t").unwrap();
    let endpoint = Endpoint::new("ws://127.0.0.1:1/ws", &dir.join("token")).unwrap();
    let (out, sent) = crate::daemon::Outbox::detached();
    let window = cx.update(|cx| {
        crate::init(cx);
        let native = Native::new();
        ClientWindow::open(cx, gpui::WindowOptions::default(), move |_, cx| {
            cx.new(|cx| {
                let mut client = Client::new(native, true, "test".into(), out, endpoint, None, None, cx.focus_handle());
                client.spaces = space(Tree::Pane(leaf("p1", "agent", Some("a1")))).into();
                client.keys.learn(&client.spaces);
                client.space_id = Some("s1".into());
                client.focus.current = Some("p1".into());
                client.link = Link::Up;
                client.awaiting_layout = false;
                client
            })
        })
        .unwrap()
    });
    let any: gpui::AnyWindowHandle = window.into();
    let mut cx = VisualTestContext::from_window(any, cx);
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear());
    Rig { cx, window, sent }
}

impl Rig {
    fn draft(&mut self) -> String {
        self.window.update(&mut self.cx, |c, _, _| c.drafts.get(&c.keys.of("a1")).cloned().unwrap_or_default()).unwrap()
    }
    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.update(|window, cx| window.draw(cx).clear());
    }
    fn typed(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.cx.update(|window, cx| window.draw(cx).clear());
    }
    /// What reached wheeld since the last call, without the attach and layout traffic every frame makes.
    fn messages(&mut self) -> Vec<String> {
        self.sent.try_iter().filter(|m| m.contains("agent_send") || m.contains("agent_unsend")).collect()
    }
}

#[gpui::test]
fn the_composer_input_holds_the_keyboard(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let focused = rig.window.update(&mut rig.cx, |c, window, cx| c.focused_input(window, cx).is_some()).unwrap();
    assert!(focused, "the agent pane's input does not hold the keyboard");
}

#[gpui::test]
fn the_caret_moves_and_typing_goes_where_it_is(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("ab");
    assert_eq!(rig.draft(), "ab");
    rig.keys("left");
    rig.typed("X");
    assert_eq!(rig.draft(), "aXb");
}

#[gpui::test]
fn command_a_selects_everything_and_typing_replaces_it(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("hello");
    rig.keys("cmd-a");
    rig.typed("Z");
    assert_eq!(rig.draft(), "Z");
}

#[gpui::test]
fn shift_return_starts_a_line_and_return_sends(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("one");
    rig.keys("shift-enter");
    rig.typed("two");
    assert_eq!(rig.draft(), "one\ntwo");
    rig.keys("enter");
    assert_eq!(rig.draft(), "");
    let input_value = rig.window.update(&mut rig.cx, |c, _, cx| c.inputs[&c.keys.of("a1")].read(cx).value().to_string()).unwrap();
    assert_eq!(input_value, "", "the input kept the sent text");
    assert!(rig.messages().iter().any(|m| m.contains("agent_send")), "no message went to wheeld");
}

#[gpui::test]
fn deleting_with_shift_held_deletes(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("Hello");
    rig.keys("shift-backspace");
    assert_eq!(rig.draft(), "Hell");
    rig.keys("left left shift-delete");
    assert_eq!(rig.draft(), "Hel");
}

#[gpui::test]
fn the_control_keys_edit_as_in_appkit(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("abcd");
    rig.keys("ctrl-h");
    assert_eq!(rig.draft(), "abc");
    rig.keys("ctrl-b ctrl-b ctrl-d");
    assert_eq!(rig.draft(), "ac");
    rig.keys("ctrl-f");
    rig.typed("X");
    assert_eq!(rig.draft(), "acX");
    rig.keys("ctrl-a ctrl-f ctrl-k");
    assert_eq!(rig.draft(), "a");
}

#[gpui::test]
fn home_and_end_scroll_and_leave_the_caret(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("ab");
    rig.keys("left home");
    rig.typed("X");
    assert_eq!(rig.draft(), "aXb");
    rig.keys("end");
    rig.typed("Y");
    assert_eq!(rig.draft(), "aXYb");
}

#[gpui::test]
fn option_up_and_down_move_by_paragraph(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("one");
    rig.keys("shift-enter");
    rig.typed("two");
    rig.keys("alt-up");
    rig.typed("A");
    assert_eq!(rig.draft(), "one\nAtwo");
    // At a paragraph's start (after a move back over the A) it goes on to the one before.
    rig.keys("left alt-up");
    rig.typed("B");
    assert_eq!(rig.draft(), "Bone\nAtwo");
    rig.keys("alt-down");
    rig.typed("C");
    assert_eq!(rig.draft(), "BoneC\nAtwo");
    rig.keys("alt-down");
    rig.typed("D");
    assert_eq!(rig.draft(), "BoneC\nAtwoD");
}

#[gpui::test]
fn option_shift_up_and_down_select_by_paragraph(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("one");
    rig.keys("shift-enter");
    rig.typed("two");
    rig.keys("alt-shift-up alt-shift-up");
    rig.typed("X");
    assert_eq!(rig.draft(), "X");
    rig.keys("shift-enter");
    rig.typed("two");
    rig.keys("cmd-up alt-shift-down");
    rig.typed("Y");
    assert_eq!(rig.draft(), "Y\ntwo");
}

#[gpui::test]
fn shift_page_up_and_down_extend_the_selection_a_page(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("one");
    rig.keys("shift-enter");
    rig.typed("two");
    rig.keys("shift-enter");
    rig.typed("three");
    rig.keys("shift-pageup");
    rig.typed("X");
    let up = rig.draft();
    assert!(up.ends_with('X') && !up.contains("three") && up.len() < "one\ntwo\nthree".len(), "Shift-Page Up selected nothing upward: {up:?}");
    rig.keys("cmd-a");
    rig.typed("one");
    rig.keys("shift-enter");
    rig.typed("two");
    rig.keys("cmd-up shift-pagedown");
    rig.typed("Y");
    let down = rig.draft();
    assert!(down.starts_with('Y') && !down.contains("one"), "Shift-Page Down selected nothing downward: {down:?}");
}

#[gpui::test]
fn control_t_swaps_the_characters_around_the_caret(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("abc");
    rig.keys("left ctrl-t");
    rig.typed("X");
    assert_eq!(rig.draft(), "acbX");
    // At the end of a line it swaps the two before the caret.
    rig.keys("ctrl-t");
    assert_eq!(rig.draft(), "acXb");
    // At the start of a line it swaps across the line break.
    rig.keys("shift-enter");
    rig.typed("cd");
    rig.keys("ctrl-a ctrl-t");
    assert_eq!(rig.draft(), "acXbc\nd");
}

#[gpui::test]
fn control_o_opens_a_line_after_the_caret(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("ab");
    rig.keys("left ctrl-o");
    rig.typed("X");
    assert_eq!(rig.draft(), "aX\nb");
}

#[gpui::test]
fn control_y_puts_back_what_control_k_took_and_leaves_the_clipboard(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("clip".into())));
    rig.typed("abcd");
    rig.keys("ctrl-a ctrl-f ctrl-k");
    assert_eq!(rig.draft(), "a");
    rig.keys("ctrl-y");
    assert_eq!(rig.draft(), "abcd");
    rig.keys("ctrl-a ctrl-y");
    assert_eq!(rig.draft(), "bcdabcd");
    assert_eq!(rig.cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text())), Some("clip".to_owned()));
}

#[gpui::test]
fn control_y_puts_back_what_command_backspace_took(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("hello world");
    rig.keys("cmd-backspace");
    assert_eq!(rig.draft(), "");
    rig.keys("ctrl-y");
    assert_eq!(rig.draft(), "hello world");
}

#[gpui::test]
fn undo_takes_back_the_typing(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("abc");
    rig.keys("cmd-z");
    assert_eq!(rig.draft(), "");
}

fn with_commands(rig: &mut Rig) {
    rig.window.update(&mut rig.cx, |c, _, _| {
        c.transcripts.entry("a1".into()).or_default().commands = Some(vec!["clear".into(), "compact".into(), "review".into()]);
    }).unwrap();
}

fn listed(rig: &mut Rig) -> Vec<String> {
    rig.window.update(&mut rig.cx, |c, _, _| c.command_matches("a1", "claude").0.into_iter().map(|r| r.name).collect()).unwrap()
}

#[gpui::test]
fn a_slash_opens_the_command_list_and_tab_takes_the_first(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_commands(&mut rig);
    rig.typed("/co");
    assert_eq!(listed(&mut rig), ["compact"]);
    rig.keys("tab");
    assert_eq!(rig.draft(), "/compact ");
    let input_value = rig.window.update(&mut rig.cx, |c, _, cx| c.inputs[&c.keys.of("a1")].read(cx).value().to_string()).unwrap();
    assert_eq!(input_value, "/compact ", "the input did not take the picked command");
    // The caret is after it: the next character follows the command.
    rig.typed("x");
    assert_eq!(rig.draft(), "/compact x");
}

#[gpui::test]
fn the_arrows_and_return_pick_a_command_and_escape_shuts_the_list(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_commands(&mut rig);
    rig.typed("/");
    assert_eq!(listed(&mut rig), ["clear", "compact", "review"]);
    rig.keys("down down enter");
    assert_eq!(rig.draft(), "/review ");
    rig.keys("backspace backspace backspace backspace backspace backspace backspace");
    assert_eq!(rig.draft(), "/");
    rig.keys("escape");
    assert_eq!(listed(&mut rig), Vec::<String>::new());
    assert_eq!(rig.draft(), "/");
    assert!(rig.messages().is_empty(), "Return on the list sent a message");
}

#[gpui::test]
fn up_in_an_empty_composer_takes_back_the_unanswered_message(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| {
        let t = c.transcripts.entry("a1".into()).or_default();
        t.event(&wheel_proto::AgentEvent::User { turn: 7, text: "first words".into() });
        t.event(&wheel_proto::AgentEvent::TurnStart { turn: 7 });
    }).unwrap();
    rig.keys("up");
    let sent = rig.messages();
    assert!(sent.iter().any(|m| m.contains("agent_unsend")), "Up took nothing back: {sent:?}");
    // Up with text in the draft moves the caret and takes nothing back.
    let mut rig2 = rig;
    rig2.typed("x");
    rig2.keys("up");
    assert!(rig2.messages().is_empty());
}

/// The test window has no repeat flag either: a repeat is a second key-down with no key-up
/// between, and a release is a `KeyUpEvent` dispatched to the window as the platform sends it.
/// A reconnect drops the transcripts; the lines drawn from them go too.
#[gpui::test]
fn a_new_connection_lays_out_a_drawn_chat_from_empty(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| {
        let t = c.transcripts.entry("a1".into()).or_default();
        t.event(&wheel_proto::AgentEvent::User { turn: 7, text: "first".into() });
        t.event(&wheel_proto::AgentEvent::TurnStart { turn: 7 });
        c.sync_columns();
        assert_eq!(c.columns["a1"].lines.chat.len(), 1);
        c.link = Link::Up;
        let endpoint = c.endpoint.clone();
        c.on_event(Event::Up(Box::new(endpoint)));
        c.transcripts.entry("a1".into()).or_default();
        c.sync_columns();
        assert!(c.columns["a1"].lines.chat.is_empty());
    }).unwrap();
}

#[gpui::test]
fn a_held_up_takes_back_one_message_per_press(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| {
        let t = c.transcripts.entry("a1".into()).or_default();
        t.event(&wheel_proto::AgentEvent::User { turn: 7, text: "first".into() });
        t.event(&wheel_proto::AgentEvent::User { turn: 8, text: "second".into() });
        t.event(&wheel_proto::AgentEvent::TurnStart { turn: 7 });
    }).unwrap();
    let unsends = |rig: &mut Rig| rig.messages().iter().filter(|m| m.contains("agent_unsend")).count();
    rig.keys("up up");
    assert_eq!(unsends(&mut rig), 1, "a held Up took back more than one message");
    let up = gpui::Keystroke::parse("up").unwrap();
    rig.cx.simulate_event(gpui::KeyUpEvent { keystroke: up });
    // wheeld's answer to the first take-back is not simulated: the message stays marked as
    // being edited, so nothing else is taken back unless that mark is cleared.
    rig.window.update(&mut rig.cx, |c, _, _| c.editing.clear()).unwrap();
    rig.keys("up");
    assert_eq!(unsends(&mut rig), 1, "Up pressed again after a release took nothing back");
}

#[gpui::test]
fn a_stopped_message_the_agent_drops_comes_back_to_the_draft(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| {
        let t = c.transcripts.entry("a1".into()).or_default();
        t.event(&wheel_proto::AgentEvent::User { turn: 7, text: "long message".into() });
        t.event(&wheel_proto::AgentEvent::TurnStart { turn: 7 });
        c.stop_turn("a1");
        c.on_retract("a1", 7);
        assert_eq!(c.drafts.get(&c.keys.of("a1")).map(String::as_str), Some("long message"));
    }).unwrap();
}

#[gpui::test]
fn the_edit_menus_paste_inserts_the_clipboard_text_at_the_caret(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("ad");
    rig.keys("left");
    rig.cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("bc".into())));
    rig.cx.dispatch_action(crate::main_menu::Paste);
    rig.cx.update(|window, cx| window.draw(cx).clear());
    assert_eq!(rig.draft(), "abcd");
}

#[gpui::test]
fn the_edit_menus_cut_and_copy_act_on_the_selection(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("hello");
    rig.keys("cmd-a");
    rig.cx.dispatch_action(crate::main_menu::Copy);
    assert_eq!(rig.cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text())), Some("hello".to_owned()));
    rig.cx.dispatch_action(crate::main_menu::Cut);
    rig.cx.update(|window, cx| window.draw(cx).clear());
    assert_eq!(rig.draft(), "");
}

#[gpui::test]
fn the_edit_menus_select_all_undo_and_redo_act_on_the_draft(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("hello");
    rig.cx.dispatch_action(crate::main_menu::Undo);
    rig.cx.update(|window, cx| window.draw(cx).clear());
    assert_eq!(rig.draft(), "", "Undo did not take the typing back");
    rig.cx.dispatch_action(crate::main_menu::Redo);
    rig.cx.update(|window, cx| window.draw(cx).clear());
    assert_eq!(rig.draft(), "hello", "Redo did not put the typing back");
    rig.cx.dispatch_action(crate::main_menu::SelectAll);
    rig.cx.dispatch_action(crate::main_menu::Cut);
    rig.cx.update(|window, cx| window.draw(cx).clear());
    assert_eq!(rig.draft(), "", "Select All then Cut left text behind");
}

#[gpui::test]
fn the_box_is_tall_enough_at_every_length_a_draft_wraps(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler as _;
    let mut rig = rig(cx);
    rig.cx.simulate_resize(gpui::size(px(500.), px(700.)));
    let mut short = vec![];
    for (i, c) in "Okay I do not think this is a strong reason ".repeat(8).chars().enumerate() {
        rig.typed(&c.to_string());
        // The caret's bottom in the text's own coordinates, and the draft box's height.
        let (caret, height) = rig.window.update(&mut rig.cx, |client, window, cx| {
            let height = client.control_bounds("a1", "draft").unwrap().3;
            let caret = client.inputs[&client.keys.of("a1")].clone().update(cx, |state, cx| {
                let end = state.value().encode_utf16().count();
                state.bounds_for_range(end..end, Default::default(), window, cx)
            });
            (f32::from(caret.unwrap().bottom()), height)
        }).unwrap();
        if caret > height + 0.5 {
            short.push((i + 1, caret, height));
        }
    }
    assert!(short.is_empty(), "{} lengths wrap past the draft box (length, caret bottom, box height): {short:?}", short.len());
}

#[gpui::test]
fn a_client_the_window_leaves_closes_its_cards_and_takes_only_its_own(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, window, cx| {
        c.open_processes("s1");
        let mut state = c.park(cx);
        assert!(c.procs.open.is_none(), "the processes card stayed open");
        // A session menu item waiting on this wheeld, which dropped while it was not shown.
        state.after_switch = Some((c.server().to_owned(), "n1".into(), "close".into()));
        c.link = Link::Down("gone".into());
        c.unpark(state, window, cx);
        assert!(c.win.after_switch.is_none(), "the item still waits on a host that could not be reached");
        // Another wheeld's client of this window dictated into its own agent `a1`.
        let mut dictation = crate::dictation::Dictation::default();
        dictation.heard = Some(crate::dictation::Heard { owner: "a1".into(), window: "test@elsewhere".into(), text: "not ours".into(), id: 1 });
        c.on_speech(&dictation, &Default::default(), &Default::default());
        assert_eq!(c.draft("a1"), "");
        dictation.heard = Some(crate::dictation::Heard { owner: "a1".into(), window: c.dictation_key(), text: "ours".into(), id: 2 });
        c.on_speech(&dictation, &Default::default(), &Default::default());
        assert!(c.draft("a1").to_lowercase().contains("ours"), "this client's own dictation was dropped");
    }).unwrap();
}

/// Two servers in the directory: this one (`mac`) with the agent pane and a terminal, and `dev` with a terminal named build.
fn with_servers(rig: &mut Rig) {
    crate::directory::clear();
    let endpoint = rig.window.update(&mut rig.cx, |c, _, _| c.endpoint.clone()).unwrap();
    let group = |key: &str, id: &str, name: &str, platform: &str| crate::directory::Group { key: key.into(), id: id.into(), name: name.into(), color: None, platform: platform.into(), icon: String::new(), up: true, restart: Default::default(), asked: None, update: None, failed: false, unpaired: false, behind: None, source: String::new(), sessions: vec![], tabs: vec![] };
    let space = |id: &str, root: Tree| Space { id: id.into(), name: id.into(), dirs: Default::default(), root, status: None, popped: vec![], backgrounded: vec![], frames: Default::default(), muted: false };
    let mut shell = leaf("p2", "terminal", None);
    shell.name = Some("shell".into());
    let mut build = leaf("p9", "terminal", None);
    build.name = Some("build".into());
    let here = Tree::Split { id: "x".into(), horizontal: true, ratio: 0.5, a: Box::new(Tree::Pane(leaf("p1", "agent", Some("a1")))), b: Box::new(Tree::Pane(shell)) };
    crate::directory::seed(group("local", "mac-id", "mac", "darwin_arm64"), endpoint.clone(), vec![space("s1", here)]);
    crate::directory::seed(group("dev-key", "dev-id", "dev", "linux_amd64"), endpoint, vec![space("work", Tree::Pane(build))]);
    rig.window.update(&mut rig.cx, |c, _, _| c.endpoint = c.endpoint.clone()).unwrap();
}

fn mention(rig: &mut Rig) -> Vec<String> {
    rig.window.update(&mut rig.cx, |c, _, _| c.mention_matches("a1").map(|(rows, _)| rows.into_iter().map(|r| format!("{}/{}", r.server_id, r.pane)).collect()).unwrap_or_default()).unwrap()
}

/// The draft with each pane chip as its sent tag, to read.
fn chipped(rig: &mut Rig) -> String {
    let mut draft = rig.draft();
    rig.window.update(&mut rig.cx, |c, _, _| {
        for range in crate::link_chips::ranges(&draft).into_iter().rev() {
            if let Some(r) = c.pane_chips.get(&draft[range.clone()]) {
                draft.replace_range(range, &crate::pane_mention::chip_tag(&r).replace(crate::pane_mention::NBSP, " "));
            }
        }
    }).unwrap();
    draft
}

#[gpui::test]
fn an_at_lists_panes_across_servers_and_tab_makes_a_chip_that_sends_its_block_once(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_servers(&mut rig);
    rig.typed("@");
    assert_eq!(mention(&mut rig), ["mac-id/p1", "mac-id/p2"], "a bare @ lists only this space, the agent first");
    rig.typed("build dev");
    assert_eq!(mention(&mut rig), ["dev-id/p9"]);
    rig.keys("tab");
    assert_eq!(chipped(&mut rig), "[pane dev/p9] ");
    rig.typed("and again [pane dev/p9] ok");
    rig.keys("enter");
    let sent = rig.messages().join("");
    assert!(sent.contains("[pane dev/p9] and again [pane dev/p9] ok"), "{sent}");
    assert_eq!(sent.matches("wheel-pane: dev dev-id p9").count(), 1, "one block for a pane named twice: {sent}");
    assert!(sent.contains("term read p9"), "{sent}");
}

#[gpui::test]
fn return_on_the_pane_list_takes_the_highlighted_pane_and_sends_nothing(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_servers(&mut rig);
    rig.typed("@");
    rig.keys("down enter");
    assert_eq!(chipped(&mut rig), "[pane mac/p2] ");
    assert!(rig.messages().is_empty(), "nothing was sent");
}

#[gpui::test]
fn a_clicked_chip_shows_its_pane_and_a_closed_pane_says_so(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_servers(&mut rig);
    let r = |pane: &str| wheel_proto::pane_ref::PaneRef { server_name: "mac".into(), server_id: "mac-id".into(), pane: pane.into(), agent: None, name: "shell".into() };
    let focused = rig.window.update(&mut rig.cx, |c, _, cx| {
        c.spaces = space(Tree::Split { id: "x".into(), horizontal: true, ratio: 0.5, a: Box::new(Tree::Pane(leaf("p1", "agent", Some("a1")))), b: Box::new(Tree::Pane(leaf("p2", "terminal", None))) }).into();
        c.open_pane_ref(&r("p2"), cx);
        c.focus.current.clone()
    }).unwrap();
    assert_eq!(focused.as_deref(), Some("p2"), "the pane has the keyboard");
    let toasts = rig.window.update(&mut rig.cx, |c, _, cx| {
        c.open_pane_ref(&r("p404"), cx);
        c.toasts().into_iter().map(|t| t.text).collect::<Vec<_>>()
    }).unwrap();
    assert!(toasts.iter().any(|t| t == "shell is closed."), "{toasts:?}");
}

#[gpui::test]
fn backspace_removes_a_chip_whole_and_leaves_the_text_before_it(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_servers(&mut rig);
    rig.typed("see @build");
    rig.keys("tab backspace backspace");
    assert_eq!(rig.draft(), "see ");
    rig.typed("x");
    assert_eq!(rig.draft(), "see x", "the caret stayed where the chip was");
}

#[gpui::test]
fn a_pasted_reference_block_collapses_to_a_chip(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_servers(&mut rig);
    let block = wheel_proto::pane_ref::PaneRef { server_name: "dev".into(), server_id: "dev-id".into(), pane: "p9".into(), agent: None, name: "build".into() }.block("terminal");
    rig.typed("look:\n");
    rig.cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(block)));
    rig.cx.dispatch_action(crate::main_menu::Paste);
    rig.cx.update(|window, cx| window.draw(cx).clear());
    assert_eq!(chipped(&mut rig), "look:\n[pane dev/p9] ");
    rig.typed("x");
    assert_eq!(chipped(&mut rig), "look:\n[pane dev/p9] x", "the caret is after the chip");
    rig.keys("enter");
    let sent = rig.messages().join("");
    assert!(sent.contains("term read p9"), "{sent}");
}

#[gpui::test]
fn an_at_word_that_matches_no_pane_goes_out_as_typed(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_servers(&mut rig);
    rig.typed("read @README.md");
    assert!(mention(&mut rig).is_empty());
    let open = rig.window.update(&mut rig.cx, |c, _, _| c.mention_matches("a1").is_some()).unwrap();
    assert!(open, "the list shows its No match row");
    rig.keys("enter");
    let sent = rig.messages().join("");
    assert!(sent.contains("read @README.md") && !sent.contains("wheel-pane"), "{sent}");
}

#[gpui::test]
fn escape_shuts_the_at_list_that_matches_nothing(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_servers(&mut rig);
    rig.typed("x @zzz");
    rig.keys("escape");
    let open = rig.window.update(&mut rig.cx, |c, _, _| c.mention_matches("a1").is_some()).unwrap();
    assert!(!open, "Esc went to the list, not on to the turn");
}

#[gpui::test]
fn escape_shuts_the_at_list_until_the_draft_changes(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    with_servers(&mut rig);
    rig.typed("@sh");
    assert_eq!(mention(&mut rig), ["mac-id/p2"]);
    rig.keys("escape");
    assert!(mention(&mut rig).is_empty());
    rig.typed("e");
    assert_eq!(mention(&mut rig), ["mac-id/p2"]);
}

#[gpui::test]
fn command_c_on_a_terminal_copies_the_terminal_selection(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, cx| {
        let mut term = leaf("p2", "terminal", None);
        term.term = Some("t1".into());
        c.spaces = space(Tree::Pane(term)).into();
        c.focus.current = Some("p2".into());
        cx.notify();
    }).unwrap();
    rig.cx.run_until_parked();
    rig.cx.update(|window, cx| window.draw(cx).clear());
    // A chat reply selected earlier, its pane no longer the one with the keyboard.
    rig.window.update(&mut rig.cx, |c, _, _| {
        c.kept_rows.borrow_mut().entry("a1".into()).or_default().insert(0, KeptRow { texts: vec![std::rc::Rc::new(wheel_views::chat::Prepared::source("from the chat"))], ..Default::default() });
        c.selection = Some(Selection { agent: "a1".into(), anchor: Pos { row: 0, block: 0, offset: 0 }, head: Pos { row: 0, block: 0, offset: 13 }, dragging: false });
        let model = c.terms.models.get_mut("t1").expect("the terminal has a model");
        model.feed(b"from the terminal");
        model.select((0, 0), (16, 0)).unwrap();
    }).unwrap();
    rig.keys("cmd-c");
    let copied = rig.cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(copied.as_deref(), Some("from the terminal"));
}

#[gpui::test]
fn a_shortcut_slots_filter_takes_typing_and_return_picks_the_top_match(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let draw = |rig: &mut Rig| {
        for _ in 0..3 {
            rig.cx.run_until_parked();
            rig.cx.update(|window, cx| window.draw(cx).clear());
        }
    };
    rig.window.update(&mut rig.cx, |c, _, cx| {
        c.spaces = space(Tree::Pane(leaf("p1", "settings", None))).into();
        cx.notify();
    }).unwrap();
    draw(&mut rig);
    // The click on a slot, on a page that has drawn.
    rig.window.update(&mut rig.cx, |c, _, cx| {
        c.settings_edit = Some(SettingsEdit::Shortcut(0));
        cx.notify();
    }).unwrap();
    draw(&mut rig);
    rig.typed("files");
    let query = rig.window.update(&mut rig.cx, |c, _, _| c.shortcut_query.clone()).unwrap();
    assert_eq!(query, "files", "the slot's filter does not hold the keyboard");
    rig.keys("enter");
    let (first, open) = rig.window.update(&mut rig.cx, |c, _, _| (c.shortcuts.borrow().0.first().cloned(), c.settings_edit.clone())).unwrap();
    assert_eq!(first.as_deref(), Some("files"));
    assert_eq!(open, None, "Return leaves the list open");
}

#[gpui::test]
fn command_c_copies_a_plugin_pages_selection_only_while_its_pane_has_the_keyboard(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| {
        let host = wheel_plugin_view::PluginHost::default();
        host.select.hold(&[("a#text", "from the"), ("b#text", "page")], 5, 4);
        c.plugins.insert("p9".into(), host);
        c.text_pane = Some("p9".into());
        c.focus.current = Some("p9".into());
    }).unwrap();
    let copy = |rig: &mut Rig| rig.window.update(&mut rig.cx, |c, _, cx| c.copy_selection(cx)).unwrap();
    assert!(copy(&mut rig));
    assert_eq!(rig.cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text())).as_deref(), Some("the\npage"));
    rig.window.update(&mut rig.cx, |c, _, _| c.focus.current = Some("p2".into())).unwrap();
    assert!(!copy(&mut rig), "the keyboard moved to another pane");
}

#[gpui::test]
fn links_are_read_again_only_when_a_chip_or_a_directory_changes(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| {
        let mut pane = leaf("p1", "terminal", None);
        c.spaces = space(Tree::Pane(pane.clone())).into();
        c.ask_probes();
        let generation = c.links.generation();
        // A terminal's label follows its directory; its chip says "Terminal" whatever it is.
        pane.label = "/tmp".into();
        c.spaces = space(Tree::Pane(pane.clone())).into();
        c.ask_probes();
        assert_eq!(c.links.generation(), generation);
        pane.title = Some("build".into());
        c.spaces = space(Tree::Pane(pane)).into();
        c.ask_probes();
        assert!(c.links.generation() > generation);
    })
    .unwrap();
}

impl Rig {
    /// Open a name or address field as the person does, and draw it.
    fn open(&mut self, open: impl FnOnce(&mut Client)) {
        self.window.update(&mut self.cx, |c, _, cx| {
            open(c);
            cx.notify();
        })
        .unwrap();
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear());
        self.cx.run_until_parked();
    }
    /// The open field's text, whether its input holds the keyboard and whether it heard so.
    fn field(&mut self) -> (String, bool, bool) {
        self.window.update(&mut self.cx, |c, window, cx| {
            let input = c.keyboard_field().expect("no field is open");
            let heard = c.fields.values().any(|f| f.input == input && f.heard_focus);
            (input.read(cx).value().to_string(), c.focused_input(window, cx) == Some(input), heard)
        })
        .unwrap()
    }
}

/// Every field opened over the client takes the keyboard with a blinking caret and the macOS
/// editing keys.
fn edits_like_a_text_box(cx: &mut TestAppContext, open: impl FnOnce(&mut Client)) {
    let mut rig = rig(cx);
    // GPUI tells only an active window's views that they got the focus.
    rig.cx.update(|window, _| window.activate_window());
    rig.cx.run_until_parked();
    rig.open(open);
    let (_, focused, heard) = rig.field();
    assert!(focused, "the field does not hold the keyboard");
    assert!(heard, "the field never heard it got the focus, so its caret does not blink");
    let opened = rig.field().0;
    rig.typed("x");
    rig.keys("cmd-z");
    assert_eq!(rig.field().0, opened, "undo must stop at what the field opened with");
    rig.keys("cmd-a");
    rig.typed("one two");
    assert_eq!(rig.field().0, "one two", "cmd-a did not select everything");
    rig.keys("cmd-a cmd-c right cmd-v");
    assert_eq!(rig.field().0, "one twoone two", "copy and paste");
    rig.keys("cmd-a cmd-x");
    assert_eq!(rig.field().0, "", "cut");
    rig.typed("last line");
    rig.keys("cmd-u");
    assert_eq!(rig.field().0, "", "cmd-u did not delete the line");
}

#[gpui::test]
fn the_space_name_field_edits_like_a_text_box(cx: &mut TestAppContext) {
    edits_like_a_text_box(cx, |c| c.begin_rename("s1"));
}

#[gpui::test]
fn the_window_name_field_edits_like_a_text_box(cx: &mut TestAppContext) {
    edits_like_a_text_box(cx, |c| c.name_edit = Some(NameEdit { target: NameTarget::Session("x".into()), draft: "wheel".into() }));
}

/// An empty pane in the composer's place, its picker's search holding the keys.
#[gpui::test]
fn the_picker_search_edits_like_a_text_box(cx: &mut TestAppContext) {
    edits_like_a_text_box(cx, |c| {
        c.spaces = space(Tree::Pane(leaf("p1", "empty", None))).into();
        c.pane_pickers.insert("p1".into(), Default::default());
    });
}

#[gpui::test]
fn the_pane_name_field_edits_like_a_text_box(cx: &mut TestAppContext) {
    edits_like_a_text_box(cx, |c| c.begin_pane_rename("p1"));
}

#[gpui::test]
fn the_picker_search_leaves_a_bound_chord_to_its_command(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.open(|c| {
        c.keymap = crate::keymap::Keymap::new(&[("usage", None)], "opt+cmd+arrow_left=usage");
        c.spaces = space(Tree::Pane(leaf("p1", "empty", None))).into();
        c.pane_pickers.insert("p1".into(), Default::default());
    });
    rig.keys("cmd-alt-left");
    assert!(rig.window.update(&mut rig.cx, |c, _, _| c.usage_open).unwrap(), "the search swallowed the chord");
}

#[gpui::test]
fn a_bound_command_u_leaves_the_draft_alone(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.window.update(&mut rig.cx, |c, _, _| c.keymap = crate::keymap::Keymap::new(&[("usage", None)], "cmd+u=usage")).unwrap();
    rig.typed("keep");
    rig.keys("cmd-u");
    assert_eq!(rig.draft(), "keep");
}

/// Switching accounts starts a new agent in the same pane.
#[gpui::test]
fn a_replaced_agent_keeps_the_panes_composer(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.typed("half typed");
    rig.window.update(&mut rig.cx, |c, _, _| {
        c.apply(crate::layout::Layout { spaces: space(Tree::Pane(leaf("p1", "agent", Some("a2")))), sessions: vec![] }, false);
    }).unwrap();
    rig.cx.update(|window, cx| window.draw(cx).clear());
    rig.typed("!");
    let draft = rig.window.update(&mut rig.cx, |c, _, _| c.drafts.get(&c.keys.of("a2")).cloned()).unwrap();
    assert_eq!(draft.as_deref(), Some("half typed!"));
}

#[test]
fn only_a_view_switch_or_another_conversation_sends_uploads_again() {
    let holding = |kind: &str, agent: &str, conversation: &str| {
        let mut pane = leaf("p1", kind, Some(agent));
        pane.visited = vec![conversation.into()];
        space(Tree::Pane(pane))
    };
    let mut keys = super::composer::ComposerKeys::default();
    assert!(keys.learn(&holding("agent", "a1", "c1")).is_empty());
    assert!(keys.learn(&holding("agent", "a2", "c1")).is_empty(), "an account switch keeps the uploads");
    assert_eq!(keys.learn(&holding("agent", "a3", "c2")), [keys.of("a1")]);
    keys.learn(&holding("terminal", "a3", "c2"));
    assert_eq!(keys.learn(&holding("agent", "a4", "c2")), [keys.of("a1")]);
}
