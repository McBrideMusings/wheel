//! Game controllers, read with GameController and sent to the one stream that takes input in the
//! pane holding the keyboard (`wheel_gpui_core::stream_pads` decides which, and who is released).
//! Everything here runs on the main thread, where GameController calls its handlers by default.
use super::StreamEmbed;
use objc2::rc::Retained;
use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};
use objc2_game_controller::{GCController, GCControllerDidConnectNotification, GCControllerDidDisconnectNotification, GCControllerPlayerIndex, GCExtendedGamepad};
use serde_json::{Value, json};
use std::{cell::RefCell, ptr::NonNull, rc::Weak};
use wheel_gpui_core::stream_pads::{self, Pads};

thread_local! {
    static SESSIONS: RefCell<Option<Vec<Weak<StreamEmbed>>>> = const { RefCell::new(None) };
    static PADS: RefCell<Pads> = RefCell::default();
    /// The pane holding the keyboard in the focused window, as the last frame reported it.
    static FOCUS: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The focused pane changed (or lost the keyboard): pads driving a stream outside it are released there.
pub fn set_focus(pane: Option<&str>) {
    FOCUS.with_borrow_mut(|f| *f = pane.map(str::to_owned));
    let live = live();
    let target = focused(&live);
    let gone = PADS.with_borrow_mut(|p| p.refocus(target.as_ref().map(|s| s.key())));
    for (pad, key) in gone {
        release(&key, pad);
    }
}

/// Send controller events to `embed` while it takes input in the key window; the first call starts watching.
pub fn add(embed: Weak<StreamEmbed>) {
    let first = SESSIONS.with_borrow_mut(|s| {
        let first = s.is_none();
        let list = s.get_or_insert_with(Vec::new);
        list.retain(|w| w.strong_count() > 0);
        list.push(embed);
        first
    });
    if !first {
        return;
    }
    // SAFETY: GameController's own list and notifications, observed on the main queue.
    unsafe {
        GCController::controllers().iter().for_each(|c| watch(&c));
        let center = NSNotificationCenter::defaultCenter();
        let main = NSOperationQueue::mainQueue();
        let connected = block2::RcBlock::new(|_: NonNull<NSNotification>| GCController::controllers().iter().for_each(|c| watch(&c)));
        let gone = block2::RcBlock::new(|note: NonNull<NSNotification>| {
            let pad = note.as_ref().object().and_then(|o| o.downcast::<GCController>().ok());
            if let Some(pad) = pad {
                unplugged(pad.playerIndex().0);
            }
        });
        // The observers last as long as the app: nothing removes them.
        std::mem::forget(center.addObserverForName_object_queue_usingBlock(Some(GCControllerDidConnectNotification), None, Some(&main), &connected));
        std::mem::forget(center.addObserverForName_object_queue_usingBlock(Some(GCControllerDidDisconnectNotification), None, Some(&main), &gone));
    }
}

fn watch(pad: &GCController) {
    // SAFETY: a connected controller, on the main thread.
    unsafe {
        if pad.playerIndex() == GCControllerPlayerIndex::IndexUnset {
            let used: Vec<isize> = GCController::controllers().iter().map(|c| c.playerIndex().0).collect();
            if let Some(free) = (0..4).find(|i| !used.contains(i)) {
                pad.setPlayerIndex(GCControllerPlayerIndex(free));
            }
        }
        let Some(gamepad) = pad.extendedGamepad() else { return };
        let owner: Retained<GCController> = Retained::retain(pad as *const GCController as *mut GCController).expect("a live controller");
        let handler = block2::RcBlock::new(move |g: NonNull<GCExtendedGamepad>, _| {
            broadcast(&event(g.as_ref(), owner.playerIndex().0));
        });
        gamepad.setValueChangedHandler(block2::RcBlock::as_ptr(&handler));
    }
}

fn live() -> Vec<std::rc::Rc<StreamEmbed>> {
    SESSIONS.with_borrow(|s| s.iter().flatten().filter_map(Weak::upgrade).filter(|s| s.wants_controllers()).collect())
}

/// The live stream in the focused pane.
fn focused(live: &[std::rc::Rc<StreamEmbed>]) -> Option<std::rc::Rc<StreamEmbed>> {
    let keys: Vec<String> = live.iter().map(|s| s.key().to_owned()).collect();
    let pane = FOCUS.with_borrow(Clone::clone);
    let key = stream_pads::target(&keys, pane.as_deref())?.to_owned();
    live.iter().find(|s| s.key() == key).cloned()
}

/// Tell stream `key` that `pad` is gone; it need not be live, a stream whose window lost the keyboard is told too.
fn release(key: &str, pad: isize) {
    let stream = SESSIONS.with_borrow(|s| s.iter().flatten().filter_map(Weak::upgrade).find(|s| s.key() == key));
    if let Some(s) = stream {
        s.send(super::frames::Input::Controller, &json!({"kind": "disconnected", "controller": pad}));
    }
}

fn unplugged(pad: isize) {
    let Some(key) = PADS.with_borrow_mut(|p| p.disconnected(pad)) else { return };
    release(&key, pad);
}

fn broadcast(event: &Value) {
    let pad = event["controller"].as_i64().unwrap_or(0) as isize;
    let live = live();
    let target = focused(&live);
    let route = PADS.with_borrow_mut(|p| p.state(pad, target.as_ref().map(|s| s.key())));
    if let Some(key) = route.release {
        release(&key, pad);
    }
    if let Some(s) = target {
        s.send(super::frames::Input::Controller, event);
    }
}

/// A controller's whole state: every button pressed or not, and each stick and trigger from -1 to 1 (triggers 0 to 1).
fn event(g: &GCExtendedGamepad, index: isize) -> Value {
    // SAFETY: a live gamepad profile on the main thread.
    unsafe {
        let pressed = |b: Option<Retained<objc2_game_controller::GCControllerButtonInput>>| b.is_some_and(|b| b.isPressed());
        let d = g.dpad();
        json!({
            "kind": "state", "controller": index,
            "buttons": {
                "a": g.buttonA().isPressed(), "b": g.buttonB().isPressed(), "x": g.buttonX().isPressed(), "y": g.buttonY().isPressed(),
                "lb": g.leftShoulder().isPressed(), "rb": g.rightShoulder().isPressed(),
                "l3": pressed(g.leftThumbstickButton()), "r3": pressed(g.rightThumbstickButton()),
                "menu": g.buttonMenu().isPressed(), "options": pressed(g.buttonOptions()), "home": pressed(g.buttonHome()),
                "up": d.up().isPressed(), "down": d.down().isPressed(), "left": d.left().isPressed(), "right": d.right().isPressed(),
            },
            "axes": {
                "lx": g.leftThumbstick().xAxis().value(), "ly": g.leftThumbstick().yAxis().value(),
                "rx": g.rightThumbstick().xAxis().value(), "ry": g.rightThumbstick().yAxis().value(),
                "lt": g.leftTrigger().value(), "rt": g.rightTrigger().value(),
            },
        })
    }
}
