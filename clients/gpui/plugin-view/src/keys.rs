//! The keys a plugin page takes, as SwiftUI's `onKeyPress`, `onExitCommand` and `keyboardShortcut`: a key goes from the
//! view holding the keyboard out through the views around it, then to the shown Buttons' shortcuts, then to a presented
//! Modal's close.

use crate::prelude::*;
use gpui::{Keystroke, Modifiers};
use serde_json::{Value as Json, json};
use wheel_luau::tree::{ViewNode, ViewTree};

/// A key event's phase, as SwiftUI's `KeyPress.Phases`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyPhase {
    Down,
    Repeat,
    Up,
}

impl KeyPhase {
    fn name(self) -> &'static str {
        match self {
            KeyPhase::Down => "down",
            KeyPhase::Repeat => "repeat",
            KeyPhase::Up => "up",
        }
    }
}

/// SwiftUI's `KeyEquivalent` names beside GPUI's key names; any other key is its character.
const NAMED: &[(&str, &str)] = &[
    ("escape", "escape"), ("return", "enter"), ("tab", "tab"), ("space", "space"), ("delete", "backspace"), ("deleteForward", "delete"),
    ("upArrow", "up"), ("downArrow", "down"), ("leftArrow", "left"), ("rightArrow", "right"), ("home", "home"), ("end", "end"),
    ("pageUp", "pageup"), ("pageDown", "pagedown"), ("clear", "clear"),
];

/// GPUI's key for SwiftUI key name `name`: a named key, or one character.
fn gpui_key(name: &str) -> Option<String> {
    if let Some((_, g)) = NAMED.iter().find(|(s, _)| *s == name) {
        return Some((*g).to_owned());
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c.to_lowercase().collect()),
        _ => None,
    }
}

/// SwiftUI's name for the key `k` presses.
fn swift_key(k: &Keystroke) -> String {
    NAMED.iter().find(|(_, g)| *g == k.key).map_or_else(|| k.key.clone(), |(s, _)| (*s).to_owned())
}

/// `EventModifiers` names, in SwiftUI's order.
fn modifier_names(m: &Modifiers) -> Vec<&'static str> {
    [(m.platform, "command"), (m.shift, "shift"), (m.alt, "option"), (m.control, "control"), (m.function, "function")]
        .into_iter().filter_map(|(on, name)| on.then_some(name)).collect()
}

/// A list of `EventModifiers` names as GPUI's modifiers; None for a name SwiftUI does not have.
fn modifiers_of(v: &Json) -> Option<Modifiers> {
    let mut m = Modifiers::default();
    for name in v.as_array()? {
        match name.as_str()? {
            "command" => m.platform = true,
            "shift" => m.shift = true,
            "option" => m.alt = true,
            "control" => m.control = true,
            "function" => m.function = true,
            _ => return None,
        }
    }
    Some(m)
}

/// Whether `a` and `b` hold the same command, shift, option and control.
fn same_modifiers(a: &Modifiers, b: &Modifiers) -> bool {
    (a.platform, a.shift, a.alt, a.control) == (b.platform, b.shift, b.alt, b.control)
}

/// The `CharacterSet`s `characters` names.
fn in_set(set: &str, c: char) -> Option<bool> {
    Some(match set {
        "letters" => c.is_alphabetic(),
        "lowercaseLetters" => c.is_lowercase(),
        "uppercaseLetters" => c.is_uppercase(),
        "decimalDigits" => c.is_ascii_digit(),
        "alphanumerics" => c.is_alphanumeric(),
        "whitespaces" => c == ' ' || c == '\t',
        "whitespacesAndNewlines" => c.is_whitespace(),
        "punctuationCharacters" => c.is_ascii_punctuation() && !"$+<=>^`|~".contains(c),
        "symbols" => "$+<=>^`|~".contains(c),
        _ => return None,
    })
}

/// Which keys an `onKeyPress` takes.
#[derive(Debug, PartialEq)]
enum Keys {
    All,
    /// GPUI key names.
    These(Vec<String>),
    /// A `CharacterSet` name.
    Characters(String),
}

/// `onKeyPress = {keys?, characters?, phases?, action}`, as SwiftUI's `onKeyPress(keys:phases:action:)`,
/// `onKeyPress(characters:phases:action:)` and `onKeyPress(phases:action:)`. `keys` is one key name or a list,
/// `phases` is `down`, `repeat`, `up`, `all` or a list of the first three (SwiftUI's `[.down, .repeat]` when absent).
#[derive(Debug, PartialEq)]
pub struct KeyPress {
    keys: Keys,
    phases: Vec<KeyPhase>,
}

impl KeyPress {
    pub fn parse(arg: &Json) -> Option<KeyPress> {
        let d = arg.as_object()?;
        d.get("action")?.as_object()?;
        let keys = match (d.get("keys"), d.get("characters")) {
            (Some(_), Some(_)) => return None,
            (Some(Json::String(k)), None) => Keys::These(vec![gpui_key(k)?]),
            (Some(Json::Array(ks)), None) if !ks.is_empty() => Keys::These(ks.iter().map(|k| k.as_str().and_then(gpui_key)).collect::<Option<_>>()?),
            (Some(_), None) => return None,
            (None, Some(Json::String(set))) => {
                in_set(set, 'a')?;
                Keys::Characters(set.clone())
            }
            (None, Some(_)) => return None,
            (None, None) => Keys::All,
        };
        let phase = |p: &Json| match p.as_str()? {
            "down" => Some(KeyPhase::Down),
            "repeat" => Some(KeyPhase::Repeat),
            "up" => Some(KeyPhase::Up),
            _ => None,
        };
        let phases = match d.get("phases") {
            None => vec![KeyPhase::Down, KeyPhase::Repeat],
            Some(Json::String(s)) if s == "all" => vec![KeyPhase::Down, KeyPhase::Repeat, KeyPhase::Up],
            Some(p @ Json::String(_)) => vec![phase(p)?],
            Some(Json::Array(ps)) if !ps.is_empty() => ps.iter().map(phase).collect::<Option<_>>()?,
            Some(_) => return None,
        };
        Some(KeyPress { keys, phases })
    }

    fn takes(&self, k: &Keystroke, phase: KeyPhase) -> bool {
        self.phases.contains(&phase) && match &self.keys {
            Keys::All => true,
            Keys::These(keys) => keys.contains(&k.key),
            Keys::Characters(set) => characters(k).is_some_and(|t| !t.is_empty() && t.chars().all(|c| in_set(set, c) == Some(true))),
        }
    }
}

/// The text key `k` types: its character, or none for a named key.
fn characters(k: &Keystroke) -> Option<String> {
    k.key_char.clone().or_else(|| (k.key.chars().count() == 1).then(|| k.key.clone()))
}

/// `keyboardShortcut`, as SwiftUI's: `"defaultAction"` (Return), `"cancelAction"` (Escape), one character with
/// Command, or `{key, modifiers}` with `modifiers` a list of `EventModifiers` names (Command when absent).
#[derive(Debug, PartialEq)]
pub struct Shortcut {
    key: String,
    modifiers: Modifiers,
}

impl Shortcut {
    pub fn parse(arg: &Json) -> Option<Shortcut> {
        let command = Modifiers { platform: true, ..Default::default() };
        match arg {
            Json::String(s) if s == "defaultAction" => Some(Shortcut { key: "enter".into(), modifiers: Modifiers::default() }),
            Json::String(s) if s == "cancelAction" => Some(Shortcut { key: "escape".into(), modifiers: Modifiers::default() }),
            Json::String(s) if s.chars().count() == 1 => Some(Shortcut { key: gpui_key(s)?, modifiers: command }),
            Json::Object(d) => Some(Shortcut {
                key: gpui_key(d.get("key")?.as_str()?)?,
                modifiers: match d.get("modifiers") { Some(m) => modifiers_of(m)?, None => command },
            }),
            _ => None,
        }
    }

    fn takes(&self, k: &Keystroke) -> bool {
        if k.key == self.key && same_modifiers(&k.modifiers, &self.modifiers) {
            return true;
        }
        // A symbol typed with Shift (`?` is ⇧/): SwiftUI's shortcut names the character, and the Shift it takes is
        // not one of the shortcut's modifiers.
        let symbol = self.key.chars().count() == 1 && !self.key.chars().all(char::is_alphanumeric);
        let typed = [Some(k.key.clone()), k.key_char.clone(), shifted(&k.key).map(str::to_owned)];
        symbol && k.modifiers.shift && !self.modifiers.shift && same_modifiers(&Modifiers { shift: false, ..k.modifiers }, &self.modifiers)
            && typed.iter().flatten().any(|t| *t == self.key)
    }
}

/// The character Shift types on key `key` of a US keyboard, for a symbol key.
fn shifted(key: &str) -> Option<&'static str> {
    const PAIRS: &[(&str, &str)] = &[
        ("`", "~"), ("1", "!"), ("2", "@"), ("3", "#"), ("4", "$"), ("5", "%"), ("6", "^"), ("7", "&"), ("8", "*"), ("9", "("), ("0", ")"),
        ("-", "_"), ("=", "+"), ("[", "{"), ("]", "}"), ("\\", "|"), (";", ":"), ("'", "\""), (",", "<"), (".", ">"), ("/", "?"),
    ];
    PAIRS.iter().find(|(k, _)| *k == key).map(|(_, s)| *s)
}

/// Whether Button `n` is the default button, `keyboardShortcut = "defaultAction"`, which the Mac draws in the accent.
pub fn is_default_button(n: &ViewNode) -> bool {
    n.modifiers().any(|m| m.get("keyboardShortcut").and_then(Json::as_str) == Some("defaultAction"))
}

/// The views a key goes through from node `from` outwards: `from`, then each view around it, nearest first.
fn outwards<'a>(tree: &'a ViewTree, from: &str) -> Vec<&'a ViewNode> {
    let mut chain: Vec<&ViewNode> = tree.all().filter(|n| crate::host::inside(from, &n.id)).collect();
    chain.sort_by_key(|n| std::cmp::Reverse(n.id.len()));
    chain
}

/// What a key goes to next: a raise of `key` on node `id` with `context`, or a press of Button `id`.
enum Taken {
    Raise { id: String, key: String, context: Json },
    Press(String),
}

/// What key `k` in phase `phase` does on `host`'s page; None leaves it to the rest of the window.
fn route<N>(host: &crate::host::PluginHost<N>, k: &Keystroke, phase: KeyPhase) -> Option<Taken> {
    let tree = &host.pane.tree;
    // A layer over the page takes the keys from it: of the Modals, sheets and Alerts drawn, the last drawn is on top.
    let mut layers: Vec<&ViewNode> = tree.modals().collect();
    let mut sheets: Vec<&ViewNode> = tree.all().filter(|n| crate::controls::is_open_sheet(n, host)).collect();
    let mut alerts: Vec<&ViewNode> = tree.all().filter(|n| crate::controls::is_presented_alert(n)).collect();
    sheets.sort_by(|a, b| a.id.cmp(&b.id));
    alerts.sort_by(|a, b| a.id.cmp(&b.id));
    layers.extend(sheets);
    layers.extend(alerts);
    let top = layers.last().copied();
    let in_scope = |id: &str| top.is_none_or(|t| crate::host::inside(id, &t.id));
    let fits = host.fits.borrow();
    let held = host.focused_embed.as_deref().filter(|id| in_scope(id) && crate::host::fits_shows(tree, &fits, id));
    let drawn = host.shortcuts.borrow();
    let with_command = k.modifiers.platform && phase != KeyPhase::Up;
    let shortcut = || -> Option<Taken> {
        if phase != KeyPhase::Down {
            return None;
        }
        let mut owners: Vec<&ViewNode> = tree.all().filter(|n| drawn.contains(&n.id) && in_scope(&n.id) && n.modifiers().any(|m| m.get("keyboardShortcut").and_then(Shortcut::parse).is_some_and(|s| s.takes(k)))).collect();
        owners.sort_by(|a, b| a.id.cmp(&b.id));
        // A shortcut on a view goes to the Button it is or the first Button inside it, as SwiftUI's reaches the
        // controls it wraps; a disabled one takes nothing.
        owners.into_iter().find_map(|o| {
            let mut buttons: Vec<&ViewNode> = tree.all().filter(|n| n.component == "Button" && crate::host::inside(&n.id, &o.id)).collect();
            buttons.sort_by(|a, b| a.id.cmp(&b.id));
            buttons.into_iter().find(|b| !disabled(tree, &b.id)).map(|b| Taken::Press(b.id.clone()))
        })
    };
    if with_command && let Some(t) = shortcut() {
        return Some(t);
    }
    if let Some(held) = held {
        // Out to the layer the view is in: the page under a Modal hears none of its keys.
        for n in outwards(tree, held).into_iter().filter(|n| in_scope(&n.id)) {
            for (i, m) in n.modifiers().enumerate() {
                if m.get("onKeyPress").and_then(KeyPress::parse).is_some_and(|p| p.takes(k, phase)) {
                    let context = json!({
                        "key": swift_key(k), "characters": characters(k).unwrap_or_default(),
                        "modifiers": modifier_names(&k.modifiers), "phase": phase.name(),
                    });
                    return Some(Taken::Raise { id: n.id.clone(), key: format!("modifiers.{i}.onKeyPress.action"), context });
                }
                if m.get("onExitCommand").is_some_and(Json::is_object) && k.key == "escape" && phase == KeyPhase::Down && same_modifiers(&k.modifiers, &Modifiers::default()) {
                    return Some(Taken::Raise { id: n.id.clone(), key: format!("modifiers.{i}.onExitCommand"), context: json!({}) });
                }
            }
        }
    }
    if !with_command && let Some(t) = shortcut() {
        return Some(t);
    }
    // Escape closes a presented Modal on top that the script lets close, as its close button's `cancelAction` does.
    let plain_escape = k.key == "escape" && phase == KeyPhase::Down && same_modifiers(&k.modifiers, &Modifiers::default());
    top.filter(|t| plain_escape && t.component == "Modal" && t.bool("presented") == Some(true) && !t.action("dismissAction").is_empty())
        .map(|t| Taken::Raise { id: t.id.clone(), key: "dismissAction".into(), context: json!({}) })
}

/// Whether node `id` or a view around it has `disabled = true`.
fn disabled(tree: &ViewTree, id: &str) -> bool {
    outwards(tree, id).iter().any(|n| n.modifiers().any(|m| m.get("disabled").and_then(Json::as_bool) == Some(true)))
}

pub trait KeyActions: PluginClient {
    /// Key `k` in phase `phase` on plugin pane `pane`, which holds the keyboard; false leaves it to the rest.
    fn plugin_key(&mut self, pane: &str, k: &Keystroke, phase: KeyPhase, cx: &mut App) -> bool {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return false };
        // A release goes to the page only after its press did, as SwiftUI's `up` phase follows the view's `down`.
        let pressed = match phase {
            KeyPhase::Up => host.keys_down.remove(&k.key),
            _ => {
                host.keys_down.insert(k.key.clone());
                true
            }
        };
        // Escape closes an open Popover before the page hears it, as an AppKit popover takes its cancel.
        if phase == KeyPhase::Down && k.key == "escape" && same_modifiers(&k.modifiers, &Modifiers::default()) && crate::host::close_popovers(host) {
            cx.refresh_windows();
            return true;
        }
        let Some(taken) = route(host, k, phase).filter(|_| pressed) else { return false };
        match taken {
            Taken::Raise { id, key, context } => {
                self.log(format!("plugin key pane={pane} key={} phase={} to={id} raise={key}", k.key, phase.name()));
                self.plugin_raise(pane, &id, &key, &context, cx);
            }
            Taken::Press(id) => {
                self.log(format!("plugin key pane={pane} key={} phase={} to={id} press", k.key, phase.name()));
                self.plugin_press(pane, &id, cx);
            }
        }
        true
    }

    /// A key released while a plugin pane holds the keyboard, for an `onKeyPress` that takes the `up` phase.
    fn plugin_key_up(&mut self, k: &Keystroke, cx: &mut App) -> bool {
        let Some(pane) = self.keyboard_pane().map(str::to_owned).filter(|p| self.plugins().contains_key(p)) else { return false };
        self.plugin_key(&pane, k, KeyPhase::Up, cx)
    }
}

impl<C: PluginClient> KeyActions for C {}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::prelude::*;
    #[allow(unused_imports)]
    use serde_json::{Value as Json, json};

    fn key(s: &str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    fn tree(view: Json) -> ViewTree {
        let mut tree = ViewTree::new();
        tree.reconcile(&wheel_luau::PaneNode::from_json(view).unwrap());
        tree
    }

    #[test]
    fn on_key_press_reads_swiftui_arguments() {
        let p = |v: Json| KeyPress::parse(&v);
        let a = json!({"type": "k"});
        assert_eq!(p(json!({"action": a})), Some(KeyPress { keys: Keys::All, phases: vec![KeyPhase::Down, KeyPhase::Repeat] }), "no keys takes every key on down and repeat");
        assert_eq!(p(json!({"keys": ["leftArrow", "x"], "phases": "up", "action": a})), Some(KeyPress { keys: Keys::These(vec!["left".into(), "x".into()]), phases: vec![KeyPhase::Up] }));
        assert_eq!(p(json!({"keys": "escape", "phases": "all", "action": a})).map(|k| k.phases.len()), Some(3));
        assert!(p(json!({"keys": ["leftArrow"]})).is_none(), "an onKeyPress with no action is refused");
        assert!(p(json!({"keys": "nope", "action": a})).is_none(), "a key SwiftUI does not name is refused");
        assert!(p(json!({"keys": "x", "characters": "letters", "action": a})).is_none(), "keys and characters are two overloads, never one");
        assert!(p(json!({"characters": "glyphs", "action": a})).is_none(), "a CharacterSet SwiftUI does not name is refused");
        assert!(p(json!({"phases": "sideways", "action": a})).is_none());
    }

    #[test]
    fn on_key_press_takes_only_its_keys_and_phases() {
        let arrows = KeyPress::parse(&json!({"keys": ["leftArrow", "rightArrow"], "action": {}})).unwrap();
        assert!(arrows.takes(&key("left"), KeyPhase::Down) && arrows.takes(&key("right"), KeyPhase::Repeat));
        assert!(!arrows.takes(&key("left"), KeyPhase::Up) && !arrows.takes(&key("a"), KeyPhase::Down));
        let letters = KeyPress::parse(&json!({"characters": "letters", "action": {}})).unwrap();
        let mut a = key("a");
        a.key_char = Some("a".into());
        assert!(letters.takes(&a, KeyPhase::Down) && !letters.takes(&key("5"), KeyPhase::Down) && !letters.takes(&key("escape"), KeyPhase::Down));
    }

    #[test]
    fn a_shortcut_reads_swiftui_forms() {
        let s = |v: Json| Shortcut::parse(&v);
        assert!(s(json!("defaultAction")).unwrap().takes(&key("enter")) && !s(json!("defaultAction")).unwrap().takes(&key("cmd-enter")));
        assert!(s(json!("cancelAction")).unwrap().takes(&key("escape")));
        assert!(s(json!("k")).unwrap().takes(&key("cmd-k")) && !s(json!("k")).unwrap().takes(&key("k")), "one character takes Command, as SwiftUI's default");
        assert!(s(json!({"key": "k", "modifiers": ["command", "shift"]})).unwrap().takes(&key("cmd-shift-k")));
        assert!(s(json!({"key": "return", "modifiers": []})).unwrap().takes(&key("enter")));
        assert!(s(json!({"key": "k", "modifiers": ["hyper"]})).is_none() && s(json!("kk")).is_none() && s(json!(3)).is_none());
    }

    #[test]
    fn a_shortcut_on_a_shifted_symbol_takes_the_shifted_key() {
        let help = Shortcut::parse(&json!("?")).unwrap();
        assert!(help.takes(&key("cmd-shift-/")), "⌘? is ⌘⇧/ on the keyboard");
        let mut typed = key("cmd-shift-?");
        typed.key_char = Some("?".into());
        assert!(help.takes(&typed), "a key named by its shifted character takes it too");
        assert!(!help.takes(&key("cmd-/")) && !help.takes(&key("shift-/")), "the slash alone, or without Command, does not");
    }

    /// A host drawing `view`, with `held` holding the keyboard and every view with a `keyboardShortcut` drawn.
    fn host(view: Json, held: Option<&str>) -> crate::host::PluginHost<()> {
        let mut host = crate::host::PluginHost::default();
        host.pane.tree = tree(view);
        let owners: Vec<String> = host.pane.tree.all().filter(|n| n.modifiers().any(|m| m.contains_key("keyboardShortcut"))).map(|n| n.id.clone()).collect();
        host.shortcuts.borrow_mut().extend(owners);
        host.focused_embed = held.and_then(|t| host.pane.tree.all().find(|n| n.props.get("text").and_then(Json::as_str) == Some(t)).map(|n| n.id.clone()));
        host
    }

    fn routed(host: &crate::host::PluginHost<()>, k: &str) -> Option<String> {
        route(host, &key(k), KeyPhase::Down).map(|t| match t {
            Taken::Raise { id, key, .. } => format!("{}:{key}", host.pane.tree.node(&id).map_or("?", |n| n.component.as_str())),
            Taken::Press(id) => format!("press:{}", host.pane.tree.node(&id).unwrap().props["action"]["type"].as_str().unwrap_or("?")),
        })
    }

    #[test]
    fn a_key_goes_out_from_the_held_view_then_to_shortcuts() {
        let page = json!({"component": "Column", "modifiers": [{"onKeyPress": {"keys": "x", "action": {"type": "outer"}}}, {"onExitCommand": {"type": "exit"}}], "children": [
            {"component": "Text", "text": "box", "modifiers": [{"focusable": true}, {"onKeyPress": {"keys": ["leftArrow"], "action": {"type": "inner"}}}]},
            {"component": "Button", "child": {"component": "Text", "text": "Go"}, "action": {"type": "go"}, "modifiers": [{"keyboardShortcut": "k"}]},
            {"component": "Button", "child": {"component": "Text", "text": "Off"}, "action": {"type": "off"}, "modifiers": [{"keyboardShortcut": "j"}, {"disabled": true}]}]});
        let h = host(page.clone(), Some("box"));
        assert_eq!(routed(&h, "left").as_deref(), Some("Text:modifiers.1.onKeyPress.action"), "the held view hears its key first");
        assert_eq!(routed(&h, "x").as_deref(), Some("Column:modifiers.0.onKeyPress.action"), "then the views around it");
        assert_eq!(routed(&h, "escape").as_deref(), Some("Column:modifiers.1.onExitCommand"));
        assert_eq!(routed(&h, "cmd-k").as_deref(), Some("press:go"));
        assert_eq!(routed(&h, "cmd-j"), None, "a disabled Button takes no shortcut");
        assert_eq!(routed(&h, "y"), None);
        let unheld = host(page.clone(), None);
        assert_eq!(routed(&unheld, "left"), None, "with no view holding the keyboard no onKeyPress hears a key");
        assert_eq!(routed(&unheld, "cmd-k").as_deref(), Some("press:go"), "a shortcut needs only the pane's keyboard");
        let undrawn = host(page, Some("box"));
        undrawn.shortcuts.borrow_mut().clear();
        assert_eq!(routed(&undrawn, "cmd-k"), None, "a shortcut the last build did not draw takes nothing");
    }

    #[test]
    fn a_presented_modal_takes_the_keys_from_the_page() {
        let h = host(json!({"component": "Column", "modifiers": [{"onExitCommand": {"type": "exit"}}], "children": [
            {"component": "Button", "child": {"component": "Text", "text": "Under"}, "action": {"type": "under"}, "modifiers": [{"keyboardShortcut": "k"}]},
            {"component": "Modal", "presented": true, "dismissAction": {"type": "close"}, "children": [
                {"component": "Text", "text": "inside", "modifiers": [{"focusable": true}]}]}]}), Some("inside"));
        assert_eq!(routed(&h, "cmd-k"), None, "a Button under the Modal takes no shortcut");
        assert_eq!(routed(&h, "escape").as_deref(), Some("Modal:dismissAction"), "Escape closes the Modal, not the page's onExitCommand");
    }
}
