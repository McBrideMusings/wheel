//! Every built-in action by id: its title and its built-in key, in wheeld's spelling. The palette, the keymap and the
//! shortcut sheet all name an action through its entry here, and `view.rs` says which can run
//! now and runs it. The keys follow Ghostty's: a Ghostty tab is a space, a split a pane.
use crate::keymap::Keymap;

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub id: String,
    pub title: String,
    /// The built-in key, in the spelling wheeld stores a `keybind` trigger in.
    pub keys: Option<String>,
}
fn action(id: &str, title: &str, keys: Option<&str>) -> Action {
    Action { id: id.to_owned(), title: title.to_owned(), keys: keys.map(str::to_owned) }
}

pub const DIRS: [(&str, &str); 4] = [("left", "arrow_left"), ("right", "arrow_right"), ("up", "arrow_up"), ("down", "arrow_down")];

/// The fixed actions, in the registry's order.
pub fn fixed() -> Vec<Action> {
    let mut list = vec![
        action("open-folder", "Open Folder…", Some("cmd+o")),
        action("new-session", "New Session", Some("cmd+n")),
        action("new-window", "New Window", Some("shift+cmd+n")),
        action("new-space", "New Space", Some("cmd+t")),
        action("rename-window", "Rename Window…", None),
        action("close-pane", "Close Pane", Some("cmd+w")),
        action("close-space", "Close Space", Some("opt+cmd+w")),
        action("close-window", "Close Window", Some("shift+cmd+w")),
        action("settings", "Settings", Some("cmd+comma")),
        action("usage", "Usage", None),
        action("dictate", "Dictate (Hold)", Some("cmd+e")),
        action("command-palette", "Command Palette…", Some("cmd+k")),
        action("shortcuts", "Keyboard Shortcuts", Some("cmd+slash")),
        action("toggle-sidebar", "Toggle Sidebar", Some("ctrl+cmd+s")),
        action("processes", "Processes", None),
        action("pin-on-top", "Pin on Top", None),
        action("mode-spaces", "Show Spaces", Some("opt+cmd+1")),
        action("split-right", "Split Right", Some("cmd+d")),
        action("split-down", "Split Down", Some("shift+cmd+d")),
        action("focus-previous", "Previous Pane", Some("cmd+bracket_left")),
        action("focus-next", "Next Pane", Some("cmd+bracket_right")),
    ];
    // ⌥⌘2 to ⌥⌘9: the pinned views in pin order (ADR-0064).
    for n in 1..=crate::view_pins::MAX {
        list.push(Action { id: format!("pin-{n}"), title: format!("Show Pinned View {n}"), keys: Some(format!("opt+cmd+{}", n + 1)) });
    }
    for (dir, arrow) in DIRS {
        list.push(Action { id: format!("focus-{dir}"), title: format!("Pane {}", capitalized(dir)), keys: Some(format!("opt+cmd+{arrow}")) });
    }
    for (dir, arrow) in DIRS {
        list.push(Action { id: format!("resize-{dir}"), title: format!("Move Divider {}", capitalized(dir)), keys: Some(format!("ctrl+cmd+{arrow}")) });
    }
    list.extend([
        action("equalize-splits", "Equalize Panes", Some("ctrl+cmd+equal")),
        action("change-pane-folder", "Change Pane Folder…", Some("cmd+l")),
        action("zoom-pane", "Zoom Pane", Some("shift+cmd+enter")),
        action("switch-view", "Switch Agent Pane Between Chat and Terminal", Some("shift+cmd+t")),
        action("reload-pane", "Reload Pane", Some("cmd+r")),
        action("duplicate-pane", "Duplicate Pane", None),
        action("pop-out-pane", "Pop Out Pane", None),
        action("background-pane", "Background Pane", None),
        action("pin-pane", "Pin or Unpin Pane", None),
        action("copy-pane-image", "Copy Pane Image", None),
        action("record-pane", "Record Pane", None),
        action("pane-info", "Pane Info", None),
        action("browser-back", "Browser Back", None),
        action("browser-forward", "Browser Forward", None),
        action("browser-home", "Browser Home", None),
        action("voice-here", "Move Voice to This Pane", None),
        action("pane-terminal", "Show a Terminal in This Pane", None),
        action("pane-browser", "Show a Browser in This Pane", None),
        action("pane-artifact", "Show an Artifact in This Pane…", None),
        action("previous-space", "Previous Space", Some("shift+cmd+bracket_left")),
        action("next-space", "Next Space", Some("shift+cmd+bracket_right")),
    ]);
    for n in 1..=8 {
        list.push(Action { id: format!("space-{n}"), title: format!("Space {n}"), keys: Some(format!("cmd+{n}")) });
    }
    list.push(action("last-space", "Last Space", Some("cmd+9")));
    list
}

/// One "Show <title>" action per view in `views` (mode id, title), with no key of its own
/// (ADR-0064); one a space does not offer is disabled there.
pub fn view_actions(views: &[(String, String)]) -> Vec<Action> {
    views.iter().map(|(mode, title)| Action { id: format!("mode-{mode}"), title: format!("Show {title}"), keys: None }).collect()
}

/// One "show this agent" action per agent whose program was found, in the picker's order.
pub fn agent_actions(agents: &[(String, String)]) -> Vec<Action> {
    agents.iter().map(|(name, title)| Action { id: format!("pane-agent-{name}"), title: format!("Start {title} in This Pane"), keys: None }).collect()
}

/// One row per `[[title.button]]` entry of the active space that has a command (ADR-0060): the
/// palette is where Spaces and Agents mode offer them. `buttons` are (id, tip).
pub fn title_button_actions(buttons: &[(String, String)]) -> Vec<Action> {
    buttons.iter().map(|(id, tip)| Action { id: format!("title-{id}"), title: if tip.is_empty() { id.clone() } else { tip.clone() }, keys: None }).collect()
}

/// Each action with its built-in key: what the `keybind` setting applies over.
pub fn defaults(all: &[Action]) -> Vec<(&str, Option<&str>)> {
    all.iter().map(|a| (a.id.as_str(), a.keys.as_deref())).collect()
}

/// The shortcut sheet's groups, in the order it shows them, each with the actions it lists.
pub fn shortcut_groups() -> Vec<(&'static str, Vec<String>)> {
    let mut spaces: Vec<String> = ["new-space", "close-space", "previous-space", "next-space"].map(String::from).to_vec();
    spaces.extend((1..=8).map(|n| format!("space-{n}")));
    spaces.push("last-space".into());
    vec![
        ("Panes", ["split-right", "split-down", "change-pane-folder", "close-pane", "focus-previous", "focus-next", "focus-left", "focus-right", "focus-up", "focus-down",
            "resize-left", "resize-right", "resize-up", "resize-down", "equalize-splits", "zoom-pane", "reload-pane", "duplicate-pane", "pop-out-pane", "background-pane", "pin-pane",
            "copy-pane-image", "record-pane", "pane-info", "dictate"].map(String::from).to_vec()),
        ("Browser", ["browser-back", "browser-forward", "browser-home"].map(String::from).to_vec()),
        ("Spaces", spaces),
        ("Windows", ["new-session", "new-window", "close-window", "rename-window", "open-folder", "toggle-sidebar", "processes", "pin-on-top", "settings", "command-palette", "shortcuts"].map(String::from).to_vec()),
        ("Views", std::iter::once("mode-spaces".to_owned()).chain((1..=crate::view_pins::MAX).map(|n| format!("pin-{n}"))).collect()),
        ("Agent", vec!["switch-view".into(), "voice-here".into()]),
    ]
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShortcutRow {
    pub id: String,
    pub title: String,
    /// The keys the keymap gives the action now, as a menu prints them; empty when unbound.
    pub keys: String,
}

/// What the shortcut sheet lists: every action in the groups with the key the keymap gives it,
/// so a `keybind` setting shows there as it does in the menus.
pub fn shortcut_sheet(all: &[Action], keymap: &Keymap) -> Vec<(&'static str, Vec<ShortcutRow>)> {
    shortcut_groups().into_iter().map(|(name, ids)| {
        (name, ids.iter().filter_map(|id| all.iter().find(|a| &a.id == id).map(|a| ShortcutRow { id: id.clone(), title: a.title.clone(), keys: keymap.symbol(id) })).collect())
    }).collect()
}

/// The actions that run what a pane header `control` runs on the focused pane: every control is
/// in the palette and takes a key, whether or not the header shows it (ADR-0065).
pub fn header_actions(control: crate::pane_header::Control) -> &'static [&'static str] {
    use crate::pane_header::Control;
    match control {
        Control::Info => &["pane-info"],
        Control::Reload => &["reload-pane"],
        Control::SplitRight => &["split-right"],
        Control::SplitDown => &["split-down"],
        Control::Duplicate => &["duplicate-pane"],
        Control::Pin => &["pin-pane"],
        Control::Pop => &["pop-out-pane"],
        Control::Background => &["background-pane"],
        Control::Zoom => &["zoom-pane"],
        Control::Screenshot => &["copy-pane-image"],
        Control::Record => &["record-pane"],
        Control::Close => &["close-pane"],
    }
}

fn capitalized(word: &str) -> String {
    let mut c = word.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pane_header_control_has_an_action_on_the_shortcut_sheet() {
        let listed: Vec<String> = shortcut_groups().into_iter().flat_map(|(_, ids)| ids).collect();
        for control in crate::pane_header::Control::ALL {
            let ids = header_actions(control);
            assert!(!ids.is_empty(), "{} has no action", control.name());
            for id in ids {
                assert!(fixed().iter().any(|a| a.id == *id) && listed.iter().any(|l| l == id), "{id} is not an action on the shortcut sheet");
            }
        }
    }

    #[test]
    fn command_r_reloads_the_pane_and_nothing_else() {
        let keyed: Vec<String> = fixed().into_iter().filter(|a| a.keys.as_deref() == Some("cmd+r")).map(|a| a.id).collect();
        assert_eq!(keyed, ["reload-pane"]);
        assert!(!fixed().iter().any(|a| a.id == "browser-reload"));
    }

    #[test]
    fn every_built_in_key_is_in_wheelds_spelling() {
        assert!(fixed().iter().all(|a| a.keys.as_deref().is_none_or(|k| crate::keymap::KeyChord::parse(k).is_some())));
    }
}
