//! The menu bar every Mac app has (Wheel, File, Edit, View, Window), built through GPUI's menus so
//! each item's tag names a GPUI action. An item whose tag names no action locks GPUI's app
//! delegate on validation, so every item comes from here.
//!
//! File, View and Window list actions from the catalog (`actions.rs`): each has its own GPUI
//! action, a window's `Client` handles it only while `action_enabled` says it can run (so the
//! menu greys out the rest), and the handler runs it through `run_action` as its key does. The
//! menus show the keys the keymap gives those actions, `keybind` setting included; the bindings
//! that carry them name the `WheelMenu` context, which no element has, so they only label the
//! menu and the client's own key handling stays the one place a key runs an action.
//!
//! Undo, Redo, Cut, Copy, Paste and Select All send `undo:`, `redo:`, `cut:`, `copy:`, `paste:` and
//! `selectAll:` along the responder chain, so a web page or terminal holding the keyboard takes
//! them as in Safari. While GPUI's view holds it, GPUI's app delegate answers them: it enables an
//! item when the window handles its action and dispatches the action, and `view.rs` runs it as the
//! typed key.
use crate::keymap::{KeyChord, Keymap};
use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType};
use std::cell::{Cell, RefCell};

gpui::actions!(edit, [Undo, Redo, Cut, Copy, Paste, SelectAll]);
gpui::actions!(wheel_app, [About, Hide, HideOthers, ShowAll, Quit, Minimize, Zoom, FullScreen]);

/// One GPUI action per catalog action a menu lists: `action` and `binding` map a catalog id to it.
macro_rules! catalog_actions {
    ($($ty:ident => $id:literal),* $(,)?) => {
        gpui::actions!(wheel_menu, [$($ty),*]);
        /// Every catalog id a menu lists.
        pub const CATALOG: &[&str] = &[$($id),*];
        /// The menu's action for catalog id `id`.
        pub fn action(id: &str) -> Option<Box<dyn gpui::Action>> {
            match id { $($id => Some(Box::new($ty)),)* _ => None }
        }
        /// The binding that labels `id`'s menu item with `keys` (GPUI's spelling).
        fn binding(id: &str, keys: &str) -> Option<KeyBinding> {
            match id { $($id => Some(KeyBinding::new(keys, $ty, Some(MENU_CONTEXT))),)* _ => None }
        }
        fn is_catalog(action: &dyn gpui::Action) -> bool {
            let any = action.as_any();
            false $(|| any.is::<$ty>())*
        }
    };
}
catalog_actions!(
    NewSession => "new-session", NewWindow => "new-window", NewSpace => "new-space", OpenFolder => "open-folder",
    ClosePane => "close-pane", CloseSpace => "close-space", CloseWindow => "close-window", RenameWindow => "rename-window",
    Settings => "settings", ShowSpaces => "mode-spaces", ToggleSidebar => "toggle-sidebar",
    CommandPalette => "command-palette", Shortcuts => "shortcuts", Processes => "processes", Usage => "usage",
    SplitRight => "split-right", SplitDown => "split-down", ZoomPane => "zoom-pane", EqualizePanes => "equalize-splits",
    SwitchView => "switch-view", ChangePaneFolder => "change-pane-folder", PinOnTop => "pin-on-top", PreviousPane => "focus-previous", NextPane => "focus-next",
    PreviousSpace => "previous-space", NextSpace => "next-space",
);

/// The context the menu's label bindings name: no element has it, so they never run on a key.
const MENU_CONTEXT: &str = "WheelMenu";

/// The catalog ids File, View and Window list, "-" a separator.
const FILE: &[&str] = &["new-session", "new-window", "new-space", "open-folder", "-", "close-pane", "close-space", "close-window", "-", "rename-window"];
const VIEW: &[&str] = &[
    "mode-spaces", "-", "toggle-sidebar", "processes", "usage", "-", "command-palette", "shortcuts", "-",
    "split-right", "split-down", "zoom-pane", "equalize-splits", "switch-view", "change-pane-folder",
];
const WINDOW_PANES: &[&str] = &["focus-previous", "focus-next", "previous-space", "next-space"];

/// The key each Edit action stands for, with ⌘ held, and whether ⇧ is held too.
pub fn key(action: &dyn gpui::Action) -> Option<(&'static str, bool)> {
    let any = action.as_any();
    if any.is::<Undo>() {
        Some(("z", false))
    } else if any.is::<Redo>() {
        Some(("z", true))
    } else if any.is::<Cut>() {
        Some(("x", false))
    } else if any.is::<Copy>() {
        Some(("c", false))
    } else if any.is::<Paste>() {
        Some(("v", false))
    } else if any.is::<SelectAll>() {
        Some(("a", false))
    } else {
        None
    }
}

/// The app-wide items' handlers and the menu bar with the built-in keys, once per app.
pub fn install(cx: &mut App) {
    thread_local!(static INSTALLED: Cell<bool> = const { Cell::new(false) });
    if INSTALLED.replace(true) {
        return;
    }
    cx.bind_keys([
        KeyBinding::new("cmd-z", Undo, None),
        KeyBinding::new("cmd-shift-z", Redo, None),
        KeyBinding::new("cmd-x", Cut, None),
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-a", SelectAll, None),
    ]);
    cx.on_action(|_: &About, cx| {
        cx.activate(true);
        // SAFETY: a standard AppKit action with no sender, on the main thread.
        objc2_app_kit::NSApplication::sharedApplication(crate::appkit::main_thread()).orderFrontStandardAboutPanel(None);
    });
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    // With no window to take them, Settings and New Window open one, as the menu bar item's popover does.
    cx.on_action(|_: &Settings, cx| {
        if let Some(menu) = crate::view::menu_bar() {
            menu.update(cx, |m, cx| m.open_settings(cx));
        }
    });
    cx.on_action(|_: &NewWindow, cx| {
        if let Some(menu) = crate::view::menu_bar() {
            menu.update(cx, |m, cx| m.open_window(None, cx));
        }
    });
    let all = crate::actions::fixed();
    sync(&Keymap::new(&crate::actions::defaults(&all), ""), cx);
}

// The chord each `CATALOG` id showed with, in its order; none before the first `sync`.
thread_local!(static SHOWN: RefCell<Option<Vec<Option<KeyChord>>>> = const { RefCell::new(None) });

/// Whether the menus show keys other than `keymap`'s: a window's render asks, then `sync`s after it.
/// Only the listed ids count, so windows whose keymaps differ elsewhere never undo each other.
pub fn stale(keymap: &Keymap) -> bool {
    SHOWN.with_borrow(|shown| shown.as_ref().is_none_or(|shown| CATALOG.iter().zip(shown).any(|(id, c)| keymap.chords.get(*id) != c.as_ref())))
}

/// Label the menus with `keymap`'s keys, setting the menu bar again only when they changed.
pub fn sync(keymap: &Keymap, cx: &mut App) {
    if !stale(keymap) {
        return;
    }
    let keys = labels(keymap);
    // The menu builder shows the first binding an action has, so the old labels go first.
    let bindings = cx.key_bindings();
    let kept: Vec<KeyBinding> = bindings.borrow().bindings().filter(|b| !is_catalog(b.action())).cloned().collect();
    {
        let mut map = bindings.borrow_mut();
        map.clear();
        map.add_bindings(kept);
        map.add_bindings(keys.iter().filter_map(|(id, k)| binding(id, k)));
        map.add_bindings([
            KeyBinding::new("cmd-h", Hide, Some(MENU_CONTEXT)),
            KeyBinding::new("alt-cmd-h", HideOthers, Some(MENU_CONTEXT)),
            KeyBinding::new("cmd-q", Quit, Some(MENU_CONTEXT)),
            KeyBinding::new("cmd-m", Minimize, Some(MENU_CONTEXT)),
            KeyBinding::new("ctrl-cmd-f", FullScreen, Some(MENU_CONTEXT)),
        ]);
    }
    cx.set_menus(menus());
    SHOWN.set(Some(CATALOG.iter().map(|id| keymap.chords.get(*id).cloned()).collect()));
}

/// Each listed catalog id with the key the keymap gives it, in GPUI's spelling.
fn labels(keymap: &Keymap) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> =
        CATALOG.iter().filter_map(|id| keymap.chords.get(*id).map(|c| ((*id).to_owned(), c.keystroke().unparse()))).collect();
    keys.sort();
    keys
}

/// The menu bar: the app menu first, as macOS always takes it.
pub fn menus() -> Vec<Menu> {
    let all = crate::actions::fixed();
    let title = |id: &str| all.iter().find(|a| a.id == id).map(|a| a.title.clone()).unwrap_or_else(|| id.to_owned());
    let items = |ids: &[&str]| -> Vec<MenuItem> {
        ids.iter().filter_map(|id| if *id == "-" { Some(MenuItem::separator()) } else { action(id).map(|a| MenuItem::Action { name: title(id).into(), action: a, os_action: None, checked: false, disabled: false }) }).collect()
    };
    let mut settings = items(&["settings"]);
    if let Some(MenuItem::Action { name, .. }) = settings.first_mut() {
        *name = "Settings…".into();
    }
    let mut app = vec![MenuItem::action("About Wheel", About), MenuItem::separator()];
    app.extend(settings);
    app.extend([
        MenuItem::separator(),
        MenuItem::os_submenu("Services", SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action("Hide Wheel", Hide),
        MenuItem::action("Hide Others", HideOthers),
        MenuItem::action("Show All", ShowAll),
        MenuItem::separator(),
        MenuItem::action("Quit Wheel", Quit),
    ]);
    let mut view = items(VIEW);
    view.extend([MenuItem::separator(), MenuItem::action("Enter Full Screen", FullScreen)]);
    let mut window = vec![MenuItem::action("Minimize", Minimize), MenuItem::action("Zoom", Zoom), MenuItem::separator()];
    window.extend(items(&["pin-on-top", "-"]));
    window.extend(items(WINDOW_PANES));
    vec![
        Menu::new("Wheel").items(app),
        Menu::new("File").items(items(FILE)),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items(view),
        Menu::new("Window").items(window),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_id_is_a_catalog_action_with_a_menu_action() {
        let all = crate::actions::fixed();
        for id in FILE.iter().chain(VIEW).chain(WINDOW_PANES).filter(|id| **id != "-") {
            assert!(CATALOG.contains(id), "{id} has no menu action");
            assert!(all.iter().any(|a| a.id == *id), "{id} is not in the catalog");
        }
    }

    #[test]
    fn labels_follow_the_keybind_setting() {
        let all = crate::actions::fixed();
        let built_in = labels(&Keymap::new(&crate::actions::defaults(&all), ""));
        assert!(built_in.contains(&("new-session".into(), "cmd-n".into())));
        assert!(built_in.contains(&("settings".into(), "cmd-,".into())));
        let rebound = labels(&Keymap::new(&crate::actions::defaults(&all), "shift+cmd+n=new-session,cmd+n=new-window"));
        assert!(rebound.contains(&("new-session".into(), "cmd-shift-n".into())), "{rebound:?}");
    }
}
