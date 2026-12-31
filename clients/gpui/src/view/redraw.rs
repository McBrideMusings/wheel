//! What a change draws again. A notify of the `Client` says anything may have changed, so every
//! agent body draws again (`observe_bodies`). A change known to reach fewer chats marks those and
//! draws the window through a view of its own, which leaves the other bodies to replay.
use super::{Client, body::Part, Event, Took, composer::ComposerKey};
use gpui::{Context, IntoElement, Render, Window, div};

/// Draws nothing; its notify makes the `Client` above it draw a frame and notifies nobody else.
pub struct Frame;

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// How often a running task's clock moves.
const CLOCK: std::time::Duration = std::time::Duration::from_secs(1);

impl Client {
    /// Draw the window's next frame, every chat and page as it was.
    pub(crate) fn redraw(&self, cx: &mut Context<Self>) {
        // A pane drawn alone wakes its drawing loop only through the client's notify, and a body
        // under a zoom's fade replays at the opacity it last drew with.
        match self.frame_view.as_ref().filter(|_| !self.is_solo() && !(self.zoom_fade && self.reduce_motion)) {
            Some(frame) => frame.update(cx, |_, cx| cx.notify()),
            None => cx.notify(),
        }
    }
    /// Draw the window's next frame, and again each chat that shows `agent`.
    pub(crate) fn redraw_agent(&mut self, agent: &str, cx: &mut Context<Self>) {
        self.redraw_part(agent, |_| true, cx);
    }
    fn redraw_part(&mut self, agent: &str, part: fn(Part) -> bool, cx: &mut Context<Self>) {
        // A card in any chat may show this agent, and voice mode draws one agent in another's pane.
        if self.voice.is_some() || self.spaces.showing(agent).any(|l| self.card_panes.contains(&l.id)) {
            return cx.notify();
        }
        let page = self.plugins.take_changed();
        self.bodies.mark(|p, of| part(of) && p.leaf.agent.as_deref() == Some(agent), page, cx);
        self.redraw(cx);
    }
    /// Draw the window's next frame, and again the foot of each chat whose composer is `key`: an
    /// input outlives the agent it was made for, and a mirror draws its source's. With `ticks`,
    /// the boxes the draft ticks changed, which the conversation draws too.
    pub(super) fn redraw_composer(&mut self, key: &ComposerKey, ticks: bool, cx: &mut Context<Self>) {
        let agent = self.bodies.placed.values().filter_map(|p| p.leaf.agent.as_ref()).find(|a| self.keys.of(a) == *key).cloned();
        match agent {
            Some(agent) if ticks => self.redraw_agent(&agent, cx),
            Some(agent) => self.redraw_part(&agent, |part| part == Part::Foot, cx),
            None => cx.notify(),
        }
    }
    /// Draw what a change of speech moved in this window.
    pub(crate) fn redraw_speech(&mut self, draw: super::SpeechDraw, cx: &mut Context<Self>) {
        match draw {
            super::SpeechDraw::Nothing => {}
            super::SpeechDraw::Composer(agent) => {
                let key = self.keys.of(&agent);
                self.redraw_composer(&key, false, cx);
            }
            super::SpeechDraw::All => cx.notify(),
        }
    }
    /// Draw the window's next frame and the sidebar's tiles, every chat and page as it was.
    pub(crate) fn redraw_tiles(&self, cx: &mut Context<Self>) {
        self.redraw(cx);
        self.redraw_sidebar(cx);
    }
    /// Take one thing the connection reported and draw what it changed. Returns whether it was a layout.
    pub(crate) fn take(&mut self, event: Event, cx: &mut Context<Self>) -> bool {
        match self.on_event(event) {
            Took::Agent(agent) => self.redraw_agent(&agent, cx),
            Took::Layout => {
                cx.notify();
                return true;
            }
            Took::Programs => {
                self.redraw_tiles(cx);
                return true;
            }
            Took::Other => cx.notify(),
        }
        false
    }
    /// While a chat this frame drew shows a running task, draw it again each second for its clock.
    pub(super) fn tick_tasks(&mut self, cx: &mut Context<Self>) {
        if self.task_clock.is_some() || self.ticking().is_empty() {
            return;
        }
        self.task_clock = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOCK).await;
            let _ = this.update(cx, |client, cx| {
                client.task_clock = None;
                for agent in client.ticking() {
                    client.redraw_agent(&agent, cx);
                }
            });
        }));
    }
    /// The agents with a running task in the chats the last frame drew.
    fn ticking(&self) -> Vec<String> {
        self.bodies.placed.values().filter_map(|p| p.leaf.agent.clone()).filter(|a| !self.tasks_of(a).is_empty()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::composer_tests::{Rig, leaf, rig, space};
    use super::*;
    use crate::layout::{Layout, Leaf, Mirror, Tree};
    use serde_json::json;

    /// The rig with agents `a1` and `a2` side by side, both drawn.
    fn two_chats(cx: &mut gpui::TestAppContext) -> Rig {
        let mut rig = rig(cx);
        show(&mut rig, both());
        // Until these arrive a chat draws a shimmer in their place, every frame.
        rig.window.update(&mut rig.cx, |c, _, cx| for agent in ["a1", "a2"] {
            c.take(message(json!({"ev":"agent_config","agent":agent,"options":[{"id":"model","name":"Model","category":"model","type":"select","current":"m","choices":[{"value":"m","name":"M"}]}]})), cx);
            c.take(footer(agent, json!([])), cx);
        }).unwrap();
        settle(&mut rig);
        rig
    }
    fn both() -> Tree {
        let pane = |id: &str, agent: &str| Box::new(Tree::Pane(leaf(id, "agent", Some(agent))));
        Tree::Split { id: "x".into(), horizontal: true, ratio: 0.5, a: pane("p1", "a1"), b: pane("p2", "a2") }
    }
    fn show(rig: &mut Rig, root: Tree) {
        rig.window.update(&mut rig.cx, |c, _, cx| {
            c.apply(Layout { spaces: space(root), sessions: vec![] }, false);
            // The panes slide to a new layout, laying each chat out at every width on the way.
            c.motion = None;
            cx.notify();
        }).unwrap();
        settle(rig);
    }
    fn footer(agent: &str, tasks: serde_json::Value) -> Event {
        message(json!({"ev":"agent_footer","agent":agent,"footer":{"directory":"/tmp","tasks":tasks}}))
    }
    fn settle(rig: &mut Rig) {
        for _ in 0..3 {
            draw(rig);
            rig.cx.run_until_parked();
        }
    }
    fn draw(rig: &mut Rig) {
        rig.cx.update(|window, cx| window.draw(cx).clear());
    }
    /// Which of the two chats a frame after `change` drew again.
    fn drew(rig: &mut Rig, change: impl FnOnce(&mut Client, &mut Context<Client>)) -> [bool; 2] {
        let draws = |rig: &mut Rig| rig.window.update(&mut rig.cx, |c, _, _| ["p1", "p2"].map(|p| c.bodies.draws.get(p).copied().unwrap_or(0))).unwrap();
        let before = draws(rig);
        rig.window.update(&mut rig.cx, |c, _, cx| change(c, cx)).unwrap();
        draw(rig);
        let after = draws(rig);
        [after[0] > before[0], after[1] > before[1]]
    }
    fn message(wire: serde_json::Value) -> Event {
        Event::Message(Box::new(serde_json::from_value(wire).unwrap()))
    }

    #[gpui::test]
    fn a_change_draws_the_chats_it_reaches(cx: &mut gpui::TestAppContext) {
        let mut rig = two_chats(cx);
        let context = || message(json!({"ev":"agent_context","agent":"a2","context":null}));
        assert_eq!(drew(&mut rig, |c, cx| c.redraw(cx)), [false, false], "a frame of an animation");
        assert_eq!(drew(&mut rig, |c, cx| { c.take(context(), cx); }), [false, true]);
        assert_eq!(drew(&mut rig, |_, cx| cx.notify()), [true, true], "a change nobody described");
        assert_eq!(drew(&mut rig, |c, cx| {
            c.card_panes.insert("p2".into());
            c.take(context(), cx);
        }), [true, true], "a card may show the other agent in any chat");
    }

    #[gpui::test]
    fn typing_draws_the_agent_that_took_the_pane_and_its_mirror(cx: &mut gpui::TestAppContext) {
        let mut rig = two_chats(cx);
        let mirror = Leaf { mirror: Some(Mirror { source: "p1".into(), title: "mirror".into() }), ..leaf("p2", "agent", Some("a3")) };
        let pane = Box::new(Tree::Pane(leaf("p1", "agent", Some("a3"))));
        show(&mut rig, Tree::Split { id: "x".into(), horizontal: true, ratio: 0.5, a: pane, b: Box::new(Tree::Pane(mirror)) });
        assert_eq!(drew(&mut rig, |c, cx| c.redraw_composer(&c.keys.of("a1"), false, cx)), [true, true]);
    }

    #[gpui::test]
    fn typing_replays_the_conversation_unless_it_ticks_a_box(cx: &mut gpui::TestAppContext) {
        let mut rig = two_chats(cx);
        let mut drew = |ticks| {
            let halves = |rig: &mut Rig| rig.window.update(&mut rig.cx, |c, _, _| [Part::Foot, Part::Column].map(|part| c.bodies.draws[&part.scope("p1")])).unwrap();
            let before = halves(&mut rig);
            rig.window.update(&mut rig.cx, |c, _, cx| c.redraw_composer(&c.keys.of("a1"), ticks, cx)).unwrap();
            draw(&mut rig);
            let after = halves(&mut rig);
            [after[0] - before[0], after[1] - before[1]]
        };
        assert_eq!(drew(false), [1, 0]);
        assert_eq!(drew(true), [1, 1]);
    }

    #[gpui::test]
    fn a_pane_in_a_tray_is_not_shown_by_its_card(cx: &mut gpui::TestAppContext) {
        let mut rig = two_chats(cx);
        let shown = rig.window.update(&mut rig.cx, |c, _, _| {
            let mut spaces = space(both());
            let mut other = space(Tree::Pane(leaf("p3", "terminal", None))).remove(0);
            other.id = "s2".into();
            other.backgrounded = vec![Tree::Pane(leaf("p5", "agent", Some("a5")))];
            spaces.push(other);
            c.spaces = spaces.into();
            c.show_pane("p5");
            c.space_id.clone()
        }).unwrap();
        assert_eq!(shown.as_deref(), Some("s1"));
    }

    #[gpui::test]
    fn only_the_chat_with_a_running_task_draws_each_second(cx: &mut gpui::TestAppContext) {
        let mut rig = two_chats(cx);
        let second = |rig: &mut Rig| {
            rig.cx.executor().advance_clock(CLOCK);
            rig.cx.run_until_parked();
        };
        let ticks = |rig: &mut Rig| rig.window.update(&mut rig.cx, |c, _, _| c.task_clock.is_some()).unwrap();
        assert!(!ticks(&mut rig), "nothing runs");
        rig.window.update(&mut rig.cx, |c, _, cx| c.take(footer("a2", json!([{"id":"t1","kind":"shell","name":"build","started_ms":0}])), cx)).unwrap();
        settle(&mut rig);
        assert!(ticks(&mut rig));
        let draws = |rig: &mut Rig| rig.window.update(&mut rig.cx, |c, _, _| ["p1", "p2"].map(|p| c.bodies.draws[p])).unwrap();
        let before = draws(&mut rig);
        second(&mut rig);
        draw(&mut rig);
        let after = draws(&mut rig);
        assert_eq!([after[0] - before[0], after[1] - before[1]], [0, 1]);
        show(&mut rig, Tree::Pane(leaf("p1", "agent", Some("a1"))));
        second(&mut rig);
        draw(&mut rig);
        assert!(!ticks(&mut rig), "the running chat is gone");
    }

    #[gpui::test]
    fn a_closed_agent_is_forgotten_and_its_stream_stops(cx: &mut gpui::TestAppContext) {
        let mut rig = two_chats(cx);
        let held = |rig: &mut Rig| rig.window.update(&mut rig.cx, |c, _, _| ["a1", "a2"].map(|a| c.transcripts.contains_key(a) && c.columns.contains_key(a))).unwrap();
        assert_eq!(held(&mut rig), [true, true]);
        rig.sent.try_iter().for_each(drop);
        rig.window.update(&mut rig.cx, |c, _, _| c.server_offer = Some(wheel_proto::Offer::ours())).unwrap();
        show(&mut rig, Tree::Pane(leaf("p1", "agent", Some("a1"))));
        assert_eq!(held(&mut rig), [true, false]);
        let sent: Vec<String> = rig.sent.try_iter().filter(|m| m.contains("agent_detach")).collect();
        assert_eq!(sent, [r#"{"op":"agent_detach","agent":"a2"}"#]);
    }
}
