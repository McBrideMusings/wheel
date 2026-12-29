//! The request card an agent pane draws above its composer, in the Racks look (HANDOFF.md §4.5):
//! what is asked, why, the request, and its buttons; Command-Return allows and Command-Delete denies
//! from the focused pane's composer (`perms::Answer::for_key`). The model is `crate::perms`.
use super::*;
use crate::perms::{self, Answer, Hands, LINE, ToolLine};
use serde_json::{Value, json};
use std::sync::Arc;
use wheel_proto::PermInfo;

impl Client {
    /// Send `choice` for request `id`. The card stays until `perm_resolved` comes back, from this
    /// client or any other.
    pub fn answer_perm(&mut self, id: &str, choice: &str) {
        if self.paused() {
            return;
        }
        self.log(format!("answering {id}: {choice}"));
        self.press(format!("perm {id} {choice}"));
        self.send(&ClientMsg::PermAnswer { req: None, id: id.to_owned(), choice: choice.to_owned() });
    }
    /// The request the agent pane `pane` draws above its composer (`composer_perm`), with its place among them all.
    pub fn perm_for_pane(&self, pane: &str) -> Option<(usize, &PermInfo)> {
        let leaf = self.spaces.iter().flat_map(|s| s.shown()).find(|l| l.id == pane && l.kind == "agent")?;
        self.composer_perm(leaf.agent.as_deref()?)
    }
    /// The request an agent pane draws above its composer, with its place among them all: its own
    /// agent's oldest, else the oldest of the agents whose panes its transcript carries cards for,
    /// so a person answers a carded agent where their hands already are.
    pub fn composer_perm(&self, agent: &str) -> Option<(usize, &PermInfo)> {
        let carded: Vec<&str> = self.transcripts.get(agent).map(|t| t.rows.iter().filter_map(|r| match &r.kind {
            wheel_gpui_core::transcript::Kind::Card(wheel_proto::CardRef::Pane { pane }) => Some(pane.as_str()),
            _ => None,
        }).filter_map(|pane| self.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane && l.kind == "agent").and_then(|l| l.agent.as_deref())).collect()).unwrap_or_default();
        perms::for_composer(&self.perms, agent, &carded)
    }
    /// The height `agent`'s card takes in an agent pane body `body` tall over a composer
    /// `composer` tall (`perms::fitted`), zero when its agent waits on nothing. The transcript
    /// keeps two lines at least.
    pub(super) fn card_height(&self, agent: Option<&str>, body: f32, composer: f32, width: f32) -> f32 {
        let room = body - LABEL - composer - footer_height(agent.and_then(|a| self.transcripts.get(a))) - STACK_GAPS - 2. * LINE;
        agent.and_then(|a| self.composer_perm(a)).map_or(0., |(_, perm)| perms::fitted(perm, self.perm_tool(perm).as_ref(), self.perm_mcp(perm, width).as_ref(), room, Hands::Pointer, false))
    }
    /// `perm`'s MCP card in a card `width` wide (`perms::mcp_block`).
    pub(super) fn perm_mcp(&self, perm: &PermInfo, width: f32) -> Option<perms::McpBlock> {
        let reported = self.settings.host.as_ref().map(|h| h.name.as_str());
        let machine = perms::mcp_machine(self.endpoint.remote.is_some(), reported, || super::sidebar::host_name(&crate::directory::groups(), &self.endpoint.server()));
        perms::mcp_block(perm, machine.as_deref(), width)
    }
    /// The logo wheeld serves for `perm`'s MCP server, once it has arrived. Fetched over HTTP the
    /// first time a card asks; the card draws a letter until then, and for a server with none.
    pub(super) fn mcp_logo(&self, perm: &PermInfo, cx: &mut Context<Self>) -> Option<Arc<gpui::Image>> {
        let path = perm.why.mcp.as_ref()?.icon.clone()?;
        if let Some(logo) = self.mcp_logos.borrow().get(&path) {
            return logo.clone();
        }
        self.mcp_logos.borrow_mut().insert(path.clone(), None);
        let (endpoint, target) = (self.endpoint.clone(), path.clone());
        let fetch = cx.background_spawn(async move { endpoint.get(&target) });
        cx.spawn(async move |this, cx| {
            let Ok(reply) = fetch.await else { return };
            if reply.status != 200 {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.mcp_logos.borrow_mut().insert(path, Some(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, reply.body))));
                cx.notify();
            });
        })
        .detach();
        None
    }
    /// The asking agent's tool line for `perm` (`perms::tool_line`), read from its transcript on
    /// every frame, so a `tool_update` that changes the row redraws the card.
    pub(super) fn perm_tool(&self, perm: &PermInfo) -> Option<ToolLine> {
        perms::tool_line(perm, &self.transcripts.get(&perm.agent)?.rows)
    }
    /// A key in the focused agent pane while its agent waits on a request: Command-Return, or
    /// Return with an empty draft, allows; Command-Delete with an empty draft, or Esc, denies (Skip,
    /// for a question). A key held
    /// down answers nothing, so a repeat that began before the card came up cannot answer it.
    pub(super) fn perm_key(&mut self, e: &KeyDownEvent) -> bool {
        let k = &e.keystroke;
        if e.is_held {
            return false;
        }
        // A card behind an open picture is not answered unseen.
        if self.keyboard_target().is_some_and(|p| self.diagrams.lightbox.is_open(&p)) {
            return false;
        }
        let Some((agent, _)) = self.focused_agent() else { return false };
        let Some((_, perm)) = self.composer_perm(&agent) else { return false };
        // The composer on screen is the focused agent's, whoever asks: a draft there means Return sends it.
        let draft_empty = self.drafts.get(&self.keys.of(&agent)).is_none_or(|d| d.trim().is_empty()) && !self.holds_attachments(&agent);
        let Some(answer) = Answer::for_key(&k.key, k.modifiers.platform, k.modifiers.shift || k.modifiers.control || k.modifiers.alt, draft_empty) else { return false };
        let Some(option) = answer.option(perm) else { return false };
        let (id, choice) = (perm.id.clone(), option.id.clone());
        self.answer_perm(&id, &choice);
        true
    }
    /// The splits above `pane` in its space (`Tree::splits_to`).
    pub fn splits_to(&self, pane: &str) -> Vec<crate::layout::SplitStep> {
        self.spaces.iter().find_map(|s| s.root.splits_to(pane)).unwrap_or_default()
    }
    /// How many card buttons the last frame drew for `agent`.
    pub fn perm_buttons_drawn(&self, agent: &str) -> usize {
        self.controls.borrow().iter().filter(|c| c.agent == agent && c.id.starts_with("perm:")).count()
    }
    /// What `/state` says about the card `pane` shows: the request, its place, and each button
    /// with its tooltip, as the Swift app's debug server does.
    pub fn perm_card_json(&self, pane: &str) -> Value {
        let keys = self.focus.current.as_deref() == Some(pane);
        match self.perm_for_pane(pane) {
            Some((position, perm)) => {
                let tool = self.perm_tool(perm);
                let width = self.mcp_width.get();
                let mcp = self.perm_mcp(perm, width);
                let logo = perm.why.mcp.as_ref().and_then(|m| m.icon.as_ref()).is_some_and(|i| self.mcp_logos.borrow().get(i).is_some_and(Option::is_some));
                json!({
                "mcp": mcp.as_ref().map(|m| json!({"heading": m.card.heading, "action": m.card.action, "subtitle": m.card.subtitle, "read_only": m.card.read_only, "logo": logo, "letter": m.card.letter, "rows": m.card.rows.iter().map(|r| json!([r.name, r.value, r.note])).collect::<Vec<_>>()})),
                "id": perm.id, "title": perm.title, "question": perms::is_question(perm), "position": position, "count": self.perms.len(),
                "tool_call": perm.tool_call,
                "tool": tool.as_ref().map(|t| json!({"glyph": t.glyph, "action": t.action, "content": t.content.iter().map(|l| l.text.as_str()).collect::<Vec<_>>()})),
                "height": perms::height(perm, tool.as_ref(), mcp.as_ref(), Hands::Pointer, false),
                "answers": perms::answers(perm).iter().map(|o| json!({"id": o.id, "name": o.name, "description": o.description})).collect::<Vec<_>>(),
                "buttons": perms::row(perm).iter().map(|b| json!({"id": b.option.id, "kind": b.option.kind, "name": b.option.name, "prominent": b.prominent, "help": perms::help(&b.option, perm, keys)})).collect::<Vec<_>>(),
                })
            }
            None => Value::Null,
        }
    }
}


/// The shared card (`wheel_views::perms::perm_card`) for a pointer, `height` tall: every press
/// sends `perm_answer`, and each button records its bounds as control `perm:<option id>`.
#[allow(clippy::too_many_arguments)]
pub(super) fn perm_card(perm: &PermInfo, tool: Option<&ToolLine>, position: usize, count: usize, keys: bool, foreign: Option<&str>, height: f32, mcp: Option<&perms::McpBlock>, logo: Option<Arc<gpui::Image>>, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Div {
    let weak = cx.entity().downgrade();
    let answer: wheel_views::perms::Answer = Rc::new(move |id: &str, choice: &str, _: &mut Window, cx: &mut App| {
        let _ = weak.update(cx, |this, cx| {
            this.answer_perm(id, choice);
            cx.notify();
        });
    });
    let agent = perm.agent.clone();
    let mark = |name: &str| Some(recorded(&agent, name, controls).into_any_element());
    wheel_views::perms::perm_card(wheel_views::perms::PermCard { perm, tool, mcp, logo, position, count, keys, foreign, height, hands: Hands::Pointer, more: false, toggle_more: None, more_icon: None, answer, mark: &mark })
}
