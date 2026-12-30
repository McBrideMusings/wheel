//! A window's key routing (wheel-9yu6.7). GPUI draws every pane, and some panes hold a native view
//! (a web page, a map, a video stream) that takes the keyboard. Here a chord GPUI's keymap runs moves
//! the keyboard to GPUI's view before it lands, a key equivalent pressed in a native view stays that
//! view's, and a check posts keys and menu items without the OS keyboard. Everything runs on the
//! main thread.
use super::main_thread;
use crate::keymap::{KeyChord, Modifiers, name_of};
use block2::RcBlock;
use objc2::{
    ClassType, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
    sel,
};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSResponder, NSView};
use objc2_foundation::{NSPoint, NSProcessInfo, NSString};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    ptr::NonNull,
    rc::Rc,
    sync::Mutex,
};

/// The keys that type no printing character, by key code, whatever the layout; the keypad's Enter is Enter.
const SPECIAL: [(u16, &str); 27] = [
    (0x24, "enter"), (0x4C, "enter"), (0x30, "tab"), (0x31, "space"), (0x33, "backspace"), (0x35, "escape"),
    (0x7B, "arrow_left"), (0x7C, "arrow_right"), (0x7D, "arrow_down"), (0x7E, "arrow_up"), (0x73, "home"), (0x77, "end"),
    (0x74, "page_up"), (0x79, "page_down"), (0x75, "delete"),
    (0x7A, "f1"), (0x78, "f2"), (0x63, "f3"), (0x76, "f4"), (0x60, "f5"), (0x61, "f6"), (0x62, "f7"), (0x64, "f8"),
    (0x65, "f9"), (0x6D, "f10"), (0x67, "f11"), (0x6F, "f12"),
];
/// The printing keys by key code, as a US keyboard names them: what a layout whose key types no
/// character a chord can name (Cyrillic, or AZERTY's digit row) is read as.
const US: [(u16, &str); 47] = [
    (0x00, "a"), (0x01, "s"), (0x02, "d"), (0x03, "f"), (0x04, "h"), (0x05, "g"), (0x06, "z"), (0x07, "x"), (0x08, "c"),
    (0x09, "v"), (0x0B, "b"), (0x0C, "q"), (0x0D, "w"), (0x0E, "e"), (0x0F, "r"), (0x10, "y"), (0x11, "t"), (0x1F, "o"),
    (0x20, "u"), (0x22, "i"), (0x23, "p"), (0x25, "l"), (0x26, "j"), (0x28, "k"), (0x2D, "n"), (0x2E, "m"),
    (0x12, "1"), (0x13, "2"), (0x14, "3"), (0x15, "4"), (0x16, "6"), (0x17, "5"), (0x18, "equal"), (0x19, "9"),
    (0x1A, "7"), (0x1B, "minus"), (0x1C, "8"), (0x1D, "0"), (0x1E, "bracket_right"), (0x21, "bracket_left"),
    (0x27, "quote"), (0x29, "semicolon"), (0x2A, "backslash"), (0x2B, "comma"), (0x2C, "slash"), (0x2F, "period"),
    (0x32, "backquote"),
];

/// The chord a key is in wheeld's spelling: its modifiers, and its key by key code for the keys that
/// type no character, else by the character the layout types for it with no modifier held, else by
/// where the key sits on a US keyboard.
fn chord(code: u16, flags: NSEventModifierFlags, typed: Option<&str>) -> Option<String> {
    let modifiers = Modifiers {
        ctrl: flags.contains(NSEventModifierFlags::Control),
        opt: flags.contains(NSEventModifierFlags::Option),
        shift: flags.contains(NSEventModifierFlags::Shift),
        cmd: flags.contains(NSEventModifierFlags::Command),
    };
    let by_code = |table: &[(u16, &str)]| table.iter().find(|(c, _)| *c == code).map(|(_, n)| (*n).to_owned());
    let one = typed.and_then(|t| {
        let mut chars = t.chars();
        chars.next().filter(|_| chars.next().is_none())
    });
    let key = by_code(&SPECIAL).or_else(|| one.and_then(name_of)).or_else(|| by_code(&US))?;
    Some(KeyChord::new(&key, modifiers).text())
}

fn event_chord(event: &NSEvent) -> Option<String> {
    let typed = event.charactersByApplyingModifiers(NSEventModifierFlags::empty()).map(|s| s.to_string());
    chord(event.keyCode(), event.modifierFlags(), typed.as_deref())
}

fn same<A, B>(a: &A, b: &B) -> bool {
    std::ptr::eq(a as *const A as *const (), b as *const B as *const ())
}

fn class_of(object: &AnyObject) -> String {
    // `-class`, not the isa: a KVO-observed WKWebView reads as WKWebView, as Swift's type(of:) does.
    // SAFETY: every NSObject answers -class with its class.
    let class: &AnyClass = unsafe { msg_send![object, class] };
    class.name().to_string_lossy().into_owned()
}

/// The test mode's app: no Dock icon, never active. Only for an app started hidden: an unseen
/// window in the person's app (a pane drawn alone for a shot) must leave the app as it is.
pub fn never_active() {
    NSApplication::sharedApplication(main_thread()).setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
}

/// One window's keys: the GPUI view `root`, the chords its keymap runs and the key monitor.
pub struct Keys {
    root: Retained<NSView>,
    /// The address of the slot view (a subview of `root`) that held the keyboard before the key
    /// `route` moved; the pane host names its pane.
    held: Cell<Option<usize>>,
    /// The chords the GPUI view runs an action for now, in wheeld's spelling (`keymap` op).
    routed: RefCell<HashSet<String>>,
    monitor: RefCell<Option<Retained<AnyObject>>>,
    /// The hardware keys held down in this window, by key code, for a fed pane's labels.
    down: RefCell<Vec<(u16, String)>>,
}

impl Keys {
    /// The keys of the window GPUI's view `root` is in. A `hidden` window is deaf to the pointer;
    /// whether the app is ever active is the app's ([`never_active`]), not one window's.
    pub fn new(root: Retained<NSView>, hidden: bool) -> Rc<Self> {
        key_equivalents_follow_the_keyboard(&root);
        if hidden {
            if let Some(window) = root.window() {
                window.setIgnoresMouseEvents(true);
            }
        }
        let keys = Rc::new(Self { root, held: Cell::new(None), routed: RefCell::default(), monitor: RefCell::default(), down: RefCell::default() });
        // Hardware keys reach the focused native view first; the pane-cycling shortcuts are the
        // GPUI view's, so a native pane hands the window's keyboard back to it for those.
        let weak = Rc::downgrade(&keys);
        let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            if let Some(keys) = weak.upgrade() {
                // SAFETY: AppKit hands the monitor a live event for the length of the call.
                let event = unsafe { event.as_ref() };
                if wheel_webkit::is_sent_to_page(event) {
                    return std::ptr::null_mut();
                }
                keys.track(event);
                if event.r#type() == NSEventType::KeyDown {
                    keys.route(event);
                }
            }
            event.as_ptr()
        });
        // SAFETY: the block returns the event it was given, which AppKit then delivers.
        *keys.monitor.borrow_mut() = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown | NSEventMask::KeyUp, &block) };
        keys
    }

    fn track(&self, event: &NSEvent) {
        let code = event.keyCode();
        let mut down = self.down.borrow_mut();
        down.retain(|(c, _)| *c != code);
        if event.r#type() != NSEventType::KeyDown {
            return;
        }
        let typed = event.charactersByApplyingModifiers(NSEventModifierFlags::empty()).map(|s| s.to_string());
        if let Some(chord) = chord(code, NSEventModifierFlags::empty(), typed.as_deref()) {
            down.push((code, chord));
        }
    }

    /// The keys held in this window now, as a feed names them. A window that is not key hears no
    /// release, so it holds none.
    pub fn held(&self) -> Vec<String> {
        if !self.root.window().is_some_and(|w| w.isKeyWindow()) {
            self.down.borrow_mut().clear();
        }
        self.down.borrow().iter().map(|(_, name)| name.replace('_', "")).collect()
    }

    /// A chord the GPUI view's keymap runs now belongs to it, wherever the keyboard is: make the
    /// GPUI view the first responder before the key lands.
    fn route(&self, event: &NSEvent) {
        let Some(window) = self.root.window() else { return };
        if !event.window(main_thread()).is_some_and(|w| same(&*w, &*window)) {
            return;
        }
        // The slot that held the keyboard is named for this key only.
        self.held.set(None);
        let responder = window.firstResponder();
        if responder.as_deref().is_some_and(|r| same(r, &*self.root)) || !event_chord(event).is_some_and(|c| self.routed.borrow().contains(&c)) {
            return;
        }
        // The slot that held the keyboard, so the GPUI view knows where cycling starts.
        let mut view = responder.and_then(|r| r.downcast::<NSView>().ok());
        while let Some(v) = view.clone() {
            // SAFETY: a view's superview is a plain getter.
            let up = unsafe { v.superview() };
            if up.as_deref().is_some_and(|s| same(s, &*self.root)) {
                break;
            }
            view = up;
        }
        self.held.set(view.map(|v| Retained::as_ptr(&v) as usize));
        let root: &NSResponder = &self.root;
        window.makeFirstResponder(Some(root));
    }

    /// The chords GPUI's keymap runs now (the `keymap` op).
    pub fn keymap(&self, chords: impl IntoIterator<Item = String>) {
        *self.routed.borrow_mut() = chords.into_iter().collect();
    }

    /// The check's key (`post_key`): real NSEvents to `NSWindow.sendEvent`, so first-responder
    /// routing and the views' own key handling run as for hardware events; nothing touches the OS
    /// keyboard or focus. `claimed_by` is the first responder's class when a view took the key down
    /// as a key equivalent.
    pub fn post_key(&self, value: &Value) -> Value {
        let text = NSString::from_str(value["text"].as_str().unwrap_or_default());
        let code = value["code"].as_u64().unwrap_or(0) as u16;
        let mut flags = NSEventModifierFlags::empty();
        for (field, flag) in [("command", NSEventModifierFlags::Command), ("shift", NSEventModifierFlags::Shift), ("control", NSEventModifierFlags::Control), ("option", NSEventModifierFlags::Option)] {
            if value[field] == true {
                flags |= flag;
            }
        }
        // An arrow, Home, End or F-key carries these two flags from a hardware keyboard.
        if value["function"] == true {
            flags |= NSEventModifierFlags::Function | NSEventModifierFlags::NumericPad;
        }
        let window = self.root.window();
        let number = window.as_ref().map_or(0, |w| w.windowNumber());
        let mut claimed = Value::Null;
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let time = NSProcessInfo::processInfo().systemUptime();
            let Some(event) = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(kind, NSPoint::ZERO, flags, time, number, None, &text, &text, false, code) else { continue };
            let Some(window) = &window else { continue };
            if kind == NSEventType::KeyDown {
                self.route(&event);
                // NSApplication offers a key down carrying Command, Control or Function to the
                // window's views as a key equivalent before the first responder gets it.
                if flags.intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Function) && window.performKeyEquivalent(&event) {
                    claimed = window.firstResponder().map_or(Value::Null, |r| json!(class_of(&r)));
                    continue;
                }
            }
            window.sendEvent(&event);
        }
        json!({"claimed_by": claimed})
    }

    /// The main menu's item for `key` with Command (and Shift with `shift`), sent as AppKit sends it from the key window:
    /// validated, from the first responder. A hidden window is never key, so the menu's own dispatch
    /// (which a web view hands a key it does not use) finds no target there.
    pub fn menu_key(&self, key: &str, shift: bool) -> Value {
        // Items with no shortcut have an empty key equivalent; an empty key names none of them.
        if key.is_empty() {
            return json!({"sent": false, "item": null});
        }
        let app = NSApplication::sharedApplication(main_thread());
        let modifiers = if shift { NSEventModifierFlags::Command | NSEventModifierFlags::Shift } else { NSEventModifierFlags::Command };
        let Some(item) = menu_item(app.mainMenu().as_deref(), key, modifiers) else { return json!({"sent": false, "item": null}) };
        let title = item.title().to_string();
        let Some(action) = item.action() else { return json!({"sent": false, "item": null}) };
        let Some(target) = target(action, &self.root) else { return json!({"sent": false, "item": title}) };
        if !validates(&target, &item) {
            return json!({"sent": false, "item": title, "target": class_of(&target), "enabled": false});
        }
        // SAFETY: the action is the menu item's own, sent to an object that responds to it.
        let sent = unsafe { app.sendAction_to_from(action, Some(&target), Some(&item)) };
        json!({"sent": sent, "item": title, "target": class_of(&target), "enabled": true})
    }

    /// GPUI's view is the window's first responder.
    pub fn root_focused(&self) -> bool {
        self.root.window().and_then(|w| w.firstResponder()).is_some_and(|r| same(&*r, &*self.root))
    }

    /// The address of the slot that held the keyboard before the last routed key.
    pub fn held_slot(&self) -> Option<usize> {
        self.held.get()
    }

    /// The window's keyboard and visibility; `panes` is empty for the pane host to fill.
    pub fn status(&self) -> Value {
        let window = self.root.window();
        let responder = window.as_ref().and_then(|w| w.firstResponder());
        json!({
            "pid": std::process::id(), "errors": [],
            "root_focused": self.root_focused(),
            "held_slot": self.held.get(),
            "first_responder": responder.map_or_else(|| "nil".to_owned(), |r| class_of(&r)),
            "key_window": window.as_ref().is_some_and(|w| w.isKeyWindow()),
            "visible": window.as_ref().is_some_and(|w| w.isVisible()),
            "app_active": NSApplication::sharedApplication(main_thread()).isActive(),
            "native_subviews": self.root.subviews().count(),
            "commands_passed_on": PASSED_ON.with_borrow(|p| p.0),
            "last_command_passed_on": PASSED_ON.with_borrow(|p| p.1.clone()),
            "panes": {},
        })
    }

    /// The window is closing: drop the key monitor.
    pub fn detach(&self) {
        if let Some(monitor) = self.monitor.borrow_mut().take() {
            // SAFETY: the monitor `addLocalMonitorForEventsMatchingMask_handler` returned.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }
}

/// The item in `menu` or its submenus whose key equivalent is `key` with `modifiers`.
fn menu_item(menu: Option<&NSMenu>, key: &str, modifiers: NSEventModifierFlags) -> Option<Retained<NSMenuItem>> {
    for item in menu?.itemArray() {
        if let Some(found) = menu_item(item.submenu().as_deref(), key, modifiers) {
            return Some(found);
        }
        if item.keyEquivalent().to_string() == key && item.keyEquivalentModifierMask() == modifiers {
            return Some(item);
        }
    }
    None
}

fn responds(object: &AnyObject, action: Sel) -> bool {
    // SAFETY: every object answers `respondsToSelector:`.
    unsafe { msg_send![object, respondsToSelector: action] }
}

/// The object a nil-targeted action reaches from `root`'s window, as AppKit looks for it: the first
/// responder and its chain (each that does not answer asked for its supplemental target), the
/// window's delegate, the application, its delegate.
fn target(action: Sel, root: &NSView) -> Option<Retained<AnyObject>> {
    let window = root.window();
    // SAFETY: `firstResponder`, `nextResponder` and `delegate` are plain getters returning objects or nil.
    let mut responder: Option<Retained<AnyObject>> = window.as_ref().and_then(|w| unsafe { msg_send![&**w, firstResponder] });
    while let Some(r) = responder {
        if responds(&r, action) {
            return Some(r);
        }
        // SAFETY: every NSResponder answers `supplementalTargetForAction:sender:` with an object or nil.
        let supplemental: Option<Retained<AnyObject>> = unsafe { msg_send![&*r, supplementalTargetForAction: action, sender: std::ptr::null::<AnyObject>()] };
        if let Some(s) = supplemental.filter(|s| responds(s, action)) {
            return Some(s);
        }
        responder = unsafe { msg_send![&*r, nextResponder] };
    }
    let app = NSApplication::sharedApplication(main_thread());
    let window_delegate: Option<Retained<AnyObject>> = window.as_ref().and_then(|w| unsafe { msg_send![&**w, delegate] });
    let app_object: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, self] };
    let app_delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, delegate] };
    [window_delegate, app_object, app_delegate].into_iter().flatten().find(|o| responds(o, action))
}

/// What AppKit asks `target` before it sends `item`'s action: `validateMenuItem:`, else
/// `validateUserInterfaceItem:`, else enabled.
fn validates(target: &AnyObject, item: &NSMenuItem) -> bool {
    // SAFETY: each is sent only to an object that responds to it, with the item it validates.
    unsafe {
        if responds(target, sel!(validateMenuItem:)) {
            return msg_send![target, validateMenuItem: item];
        }
        if responds(target, sel!(validateUserInterfaceItem:)) {
            return msg_send![target, validateUserInterfaceItem: item];
        }
    }
    true
}

/// GPUI's view classes whose `performKeyEquivalent:` or `doCommandBySelector:` was replaced, each
/// with GPUI's own, by class address and selector.
static REPLACED: Mutex<Vec<(usize, Sel, Imp)>> = Mutex::new(Vec::new());

type PerformKeyEquivalent = unsafe extern "C-unwind" fn(*const NSView, Sel, *const NSEvent) -> Bool;
type DoCommandBySelector = unsafe extern "C-unwind" fn(*const NSView, Sel, Sel);

/// While a native pane's view inside GPUI's holds the keyboard, a key equivalent goes to the views
/// under GPUI's, as NSView passes one on, instead of to GPUI. AppKit offers a key carrying Command,
/// Control or Function (an arrow, ⌘C) to every view in the window before the first responder, and
/// GPUI's view holds every pane's native view, so GPUI sent an arrow pressed in a web page to its own
/// text input context, which typed the key's character (0x1C for left) into the page. Every chord
/// GPUI's keymap runs moves the keyboard to GPUI's view before it lands (`Keys::route`), so none of
/// them is lost.
///
/// A command such a view sends up its responder chain (`doCommandBySelector:`) goes on past GPUI's
/// view as NSResponder passes one on, too. GPUI's answers every command and passes none on, and
/// WebKit learns that a page left a key unhandled only when the key's command reaches the end of the
/// web view's chain: with GPUI's view in that chain, WebKit took ⌘C, ⌘X, ⌘V and ⌘A as handled by the
/// page and never handed them to the Edit menu, so nothing was copied, cut, pasted or selected.
fn key_equivalents_follow_the_keyboard(view: &NSView) {
    let perform: PerformKeyEquivalent = perform_key_equivalent;
    let command: DoCommandBySelector = do_command_by_selector;
    // SAFETY: each replacement has its selector's signature (`- (BOOL)performKeyEquivalent:(NSEvent *)`, `- (void)doCommandBySelector:(SEL)`).
    unsafe {
        replace(view, sel!(performKeyEquivalent:), std::mem::transmute::<PerformKeyEquivalent, Imp>(perform));
        replace(view, sel!(doCommandBySelector:), std::mem::transmute::<DoCommandBySelector, Imp>(command));
    }
}

/// Put `ours` in place of the view class's own `sel`, keeping it to call; a class that does not
/// override NSView's method is left alone.
///
/// # Safety
/// `ours` has the selector's signature.
unsafe fn replace(view: &NSView, sel: Sel, ours: Imp) {
    let class: &'static AnyClass = view.class();
    let mut replaced = REPLACED.lock().unwrap();
    if replaced.iter().any(|(c, s, _)| *c == class as *const AnyClass as usize && *s == sel) {
        return;
    }
    let (Some(own), Some(base)) = (class.instance_method(sel), NSView::class().instance_method(sel)) else { return };
    // A class that does not override it answers with NSView's own method.
    if std::ptr::eq(own, base) {
        return;
    }
    // SAFETY: the caller's promise.
    let gpui = unsafe { own.set_implementation(ours) };
    replaced.push((class as *const AnyClass as usize, sel, gpui));
}

/// The native pane's view inside `view` that holds the keyboard, if one does.
fn native_holder(view: &NSView) -> Option<Retained<NSView>> {
    let held = view.window().and_then(|w| w.firstResponder()).and_then(|r| r.downcast::<NSView>().ok());
    held.filter(|h| !same(&**h, view) && h.isDescendantOf(view))
}

/// The implementation `view` runs for `sel`: NSView's while a native pane's view inside it holds the
/// keyboard, else GPUI's own, found on the view's class or the nearest superclass it was replaced on.
fn implementation(view: &NSView, sel: Sel) -> Option<Imp> {
    if native_holder(view).is_some() {
        return NSView::class().instance_method(sel).map(|m| m.implementation());
    }
    let replaced = REPLACED.lock().unwrap();
    std::iter::successors(Some(view.class()), |c| c.superclass()).find_map(|c| replaced.iter().find(|(r, s, _)| *r == c as *const AnyClass as usize && *s == sel).map(|(_, _, imp)| *imp))
}

unsafe extern "C-unwind" fn perform_key_equivalent(this: *const NSView, sel: Sel, event: *const NSEvent) -> Bool {
    // SAFETY: AppKit sends this to a live view with a live event.
    let Some(imp) = implementation(unsafe { &*this }, sel) else { return Bool::NO };
    // SAFETY: both are `performKeyEquivalent:` implementations, with that signature.
    unsafe { std::mem::transmute::<Imp, PerformKeyEquivalent>(imp)(this, sel, event) }
}

// How many commands a native view sent up past GPUI's view, and the last one's selector (status
// fields `commands_passed_on` and `last_command_passed_on`).
thread_local!(static PASSED_ON: RefCell<(u64, String)> = const { RefCell::new((0, String::new())) });

unsafe extern "C-unwind" fn do_command_by_selector(this: *const NSView, sel: Sel, command: Sel) {
    // SAFETY: AppKit sends this to a live view.
    let view = unsafe { &*this };
    if let Some(holder) = native_holder(view) {
        let name = command.name().to_string_lossy().into_owned();
        let from = class_of(&holder);
        crate::applog::info(crate::applog::area::UI, &format!("key command {name} from {from} passed on past the client's view"));
        PASSED_ON.with_borrow_mut(|p| *p = (p.0 + 1, name));
    }
    let Some(imp) = implementation(view, sel) else { return };
    // SAFETY: both are `doCommandBySelector:` implementations, with that signature.
    unsafe { std::mem::transmute::<Imp, DoCommandBySelector>(imp)(this, sel, command) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_as_chords_by_code_then_character_then_us_place() {
        let cmd = NSEventModifierFlags::Command;
        // A key that types nothing is read by its code, whatever it types.
        assert_eq!(chord(0x7B, cmd | NSEventModifierFlags::Control, Some("\u{F702}")).as_deref(), Some("ctrl+cmd+arrow_left"));
        assert_eq!(chord(0x4C, NSEventModifierFlags::empty(), Some("\u{3}")).as_deref(), Some("enter"));
        // A printing key by what the layout types for it: Dvorak's key at QWERTY's `]` types `=`.
        assert_eq!(chord(0x1E, cmd, Some("=")).as_deref(), Some("cmd+equal"));
        assert_eq!(chord(0x21, cmd | NSEventModifierFlags::Shift, Some("[")).as_deref(), Some("shift+cmd+bracket_left"));
        // A layout typing a character no chord names (Cyrillic) is read by the key's US place.
        assert_eq!(chord(0x02, cmd, Some("в")).as_deref(), Some("cmd+d"));
        assert_eq!(chord(0x7F, cmd, None), None);
    }
}
