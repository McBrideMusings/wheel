//! A page's ⋯ menu on the phone (`apple/iOS/Sources/PaneMenu.swift`): what the Mac's pane header
//! offers for the pane on screen, as a platform-free list a client turns into its own menu. Each
//! entry's id names what it does (`run` in the client); a refusal comes back from wheeld.
use crate::layout::Leaf;
use wheel_proto::{AgentInfo, PaneView};

/// The harnesses whose conversation shows either as a chat or in their own terminal.
pub const SWITCHABLE_AGENTS: [&str; 2] = ["claude", "codex"];

/// The other way `leaf` can show its conversation: a chat for a terminal running Claude Code or
/// Codex whose program wheeld found, the agent's own terminal for an agent pane running one.
pub fn other_view(leaf: &Leaf, agents: &[AgentInfo]) -> Option<PaneView> {
    let switchable = leaf.harness.as_deref().filter(|h| SWITCHABLE_AGENTS.contains(h));
    match leaf.kind.as_str() {
        "terminal" => switchable.filter(|h| agents.iter().any(|a| a.found && a.name == *h)).map(|_| PaneView::Agent),
        "agent" => switchable.map(|_| PaneView::Terminal),
        _ => None,
    }
}

/// Whether closing or changing `leaf` ends a shell or an agent, so the person confirms first. A
/// mirror's source keeps running.
pub fn ends_something(leaf: &Leaf) -> bool {
    leaf.mirror.is_none() && matches!(leaf.kind.as_str(), "terminal" | "agent")
}

/// What closing or changing `leaf` ends, as the Mac's close button words it.
pub fn ends_text(leaf: &Leaf) -> &'static str {
    match leaf.kind.as_str() {
        "terminal" => "The shell in this pane is killed.",
        "agent" => "This agent ends.",
        _ => "",
    }
}

/// One menu entry: an action, a submenu (`children`), or a group drawn inline between dividers
/// (`inline`, no title).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub symbol: Option<String>,
    pub enabled: bool,
    pub destructive: bool,
    /// A choice among its siblings that is the current one (a checkmark).
    pub checked: bool,
    pub children: Vec<Entry>,
    pub inline: bool,
    /// The submenu's children are one choice (`checked` marks it).
    pub single: bool,
}

impl Entry {
    pub fn action(id: &str, title: &str, symbol: &str) -> Entry {
        Entry { id: id.into(), title: title.into(), symbol: Some(symbol.into()).filter(|s: &String| !s.is_empty()), enabled: true, destructive: false, checked: false, children: vec![], inline: false, single: false }
    }
    pub fn submenu(id: &str, title: &str, symbol: &str, children: Vec<Entry>) -> Entry {
        Entry { children, ..Entry::action(id, title, symbol) }
    }
    /// A group between dividers.
    pub fn group(children: Vec<Entry>) -> Entry {
        Entry { inline: true, ..Entry::submenu("", "", "", children) }
    }
    pub fn enabled(mut self, on: bool) -> Entry {
        self.enabled = on;
        self
    }
    pub fn destructive(mut self) -> Entry {
        self.destructive = true;
        self
    }
    pub fn checked(mut self, on: bool) -> Entry {
        self.checked = on;
        self
    }
}

/// What the menu is drawn for.
pub struct Facts<'a> {
    pub leaf: &'a Leaf,
    /// wheeld answers; everything that asks it is off while it does not.
    pub connected: bool,
    /// wheeld offers `pane_push`, and the pane sends no push of its own.
    pub offers_push: bool,
    pub agents: &'a [AgentInfo],
    /// The phone has the pin sheet and Settings (later slices); off until then.
    pub pins: bool,
    pub settings: bool,
}

/// The pane's entries, after any the header adds above them: the pane's actions (all off while
/// wheeld does not answer), Pin, Settings, Close.
pub fn entries(f: &Facts) -> Vec<Entry> {
    let leaf = f.leaf;
    let mirrored = leaf.mirror.is_some();
    let mut asks = vec![Entry::action("info", "Pane info", "info.circle")];
    if !["empty", "terminal", "agent", "web", "browser", "plugin", "files"].contains(&leaf.kind.as_str()) {
        // A kind this build does not know can't be split from here.
    } else {
        asks.push(Entry::action("split-right", "Split Right", "square.split.2x1"));
        asks.push(Entry::action("split-down", "Split Down", "square.split.1x2"));
    }
    if !mirrored && let Some(view) = other_view(leaf, f.agents) {
        asks.push(match view {
            PaneView::Agent => Entry::action("view-chat", "Show as Chat", "bubble.left.and.text.bubble.right"),
            PaneView::Terminal => Entry::action("view-terminal", "Show in Terminal", "terminal"),
        });
    }
    let mut kinds = vec![Entry::action("kind-empty", "Empty", "square.dashed"), Entry::action("kind-terminal", "Terminal", "apple.terminal")];
    for agent in f.agents.iter().filter(|a| a.found) {
        kinds.push(Entry::action(&format!("kind-agent:{}", agent.name), &capitalized(&agent.name), "sparkle"));
    }
    kinds.push(Entry::action("kind-browser", "Browser…", "globe"));
    asks.push(Entry::submenu("kind", "Change kind", "arrow.triangle.2.circlepath", kinds));
    if !mirrored && f.offers_push {
        asks.push(if leaf.quiet { Entry::action("push-on", "Turn Notifications On", "bell") } else { Entry::action("push-off", "Turn Notifications Off", "bell.slash") });
    }
    let asks = asks.into_iter().map(|e| e.enabled(f.connected)).collect();
    vec![
        Entry::group(asks),
        Entry::action("pin", "Pin", "pin").enabled(f.pins),
        Entry::group(vec![Entry::action("settings", "Settings", "gearshape").enabled(f.settings)]),
        Entry::group(vec![Entry::action("close", "Close", "xmark").destructive().enabled(f.connected)]),
    ]
}

/// The pane pill's +: a pane beside the shown one, as each agent wheeld found, a terminal, a
/// browser or an empty pane (`new-agent:<name>`, `new-terminal`, `new-browser`, `new-empty`).
pub fn new_pane_entries(agents: &[AgentInfo]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = agents.iter().filter(|a| a.found).map(|a| Entry::action(&format!("new-agent:{}", a.name), &capitalized(&a.name), "sparkle")).collect();
    entries.push(Entry::action("new-terminal", "Terminal", "apple.terminal"));
    entries.push(Entry::action("new-browser", "Browser", "globe"));
    entries.push(Entry::action("new-empty", "Empty", "square.dashed"));
    entries
}

/// `claude` as `Claude`.
pub(crate) fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(kind: &str, harness: Option<&str>) -> Leaf {
        Leaf { id: "p1".into(), kind: kind.into(), label: String::new(), term: None, url: None, scope: None, agent: None, harness: harness.map(Into::into), status: None, name: None, title: None, visited: vec![], mirror: None, quiet: false, program: None, files: None }
    }

    fn agent(name: &str, found: bool) -> AgentInfo {
        AgentInfo { name: name.into(), command: name.into(), home: None, path: None, found, why: None, skills: Default::default() }
    }

    fn ids(entries: &[Entry]) -> Vec<String> {
        entries.iter().flat_map(|e| if e.inline { ids(&e.children) } else { vec![e.id.clone()] }).collect()
    }

    #[test]
    fn a_terminal_running_claude_offers_the_chat_and_every_found_agent() {
        let agents = [agent("claude", true), agent("pi", false)];
        let term = leaf("terminal", Some("claude"));
        let menu = entries(&Facts { leaf: &term, connected: true, offers_push: true, agents: &agents, pins: false, settings: false });
        assert_eq!(ids(&menu), ["info", "split-right", "split-down", "view-chat", "kind", "push-off", "pin", "settings", "close"]);
        let kinds = &menu[0].children.iter().find(|e| e.id == "kind").unwrap().children;
        assert_eq!(kinds.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["kind-empty", "kind-terminal", "kind-agent:claude", "kind-browser"]);
        assert!(ends_something(&term));
    }

    #[test]
    fn offline_turns_off_what_asks_wheeld_but_not_pin() {
        let web = leaf("web", None);
        let menu = entries(&Facts { leaf: &web, connected: false, offers_push: false, agents: &[], pins: true, settings: true });
        assert!(menu[0].children.iter().all(|e| !e.enabled));
        assert!(menu[1].enabled && !menu[3].children[0].enabled);
        assert_eq!(other_view(&leaf("agent", Some("pi")), &[]), None);
        assert_eq!(other_view(&leaf("agent", Some("codex")), &[]), Some(PaneView::Terminal));
    }

    #[test]
    fn the_new_pane_menu_lists_found_agents_then_the_other_kinds() {
        let menu = new_pane_entries(&[agent("claude", true), agent("codex", false)]);
        assert_eq!(ids(&menu), ["new-agent:claude", "new-terminal", "new-browser", "new-empty"]);
        assert_eq!(menu[0].title, "Claude");
    }
}
