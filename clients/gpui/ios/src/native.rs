//! UIKit's own menus and alerts, for the controls SwiftUI draws with them (`Menu`,
//! `confirmationDialog`, `alert` with a text field). A menu lives on a transparent UIButton laid
//! over the GPUI element that shows it, so a finger's tap opens the real UIMenu where the element
//! is; an alert is a UIAlertController over the window. What the person picks comes back to the
//! app as a `Picked` on the channel `start` returns.
use block::ConcreteBlock;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use objc::runtime::{BOOL, NO, Object, YES};
use objc::{class, msg_send, sel, sel_impl};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use wheel_gpui_core::pane_menu::Entry;

/// What the person chose: `key` names the menu or alert, `id` the entry or button, and `text` an
/// alert's field.
#[derive(Clone, Debug)]
pub struct Picked {
    pub key: String,
    pub id: String,
    pub text: Option<String>,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// One menu as the frame described it: its label, its entries, and where paint laid it (none
/// when this frame did not).
struct Model {
    label: String,
    entries: Vec<Entry>,
    frame: Option<CGRect>,
}

/// One menu's UIButton and what was last applied to it.
struct Button {
    view: *mut Object,
    entries: Vec<Entry>,
    frame: CGRect,
}

/// An alert waiting to be presented.
struct Alert {
    key: String,
    title: String,
    message: String,
    sheet: bool,
    field: Option<String>,
    buttons: Vec<(String, String, isize)>,
}

#[derive(Default)]
struct State {
    sender: Option<UnboundedSender<Picked>>,
    menus: HashMap<String, Model>,
    buttons: HashMap<String, Button>,
    alerts: Vec<Alert>,
    scheduled: bool,
}

thread_local! {
    // UIKit runs on the main thread, as GPUI does on iOS.
    static STATE: RefCell<State> = RefCell::default();
}

unsafe extern "C" {
    static _dispatch_main_q: std::ffi::c_void;
    fn dispatch_async_f(queue: *const std::ffi::c_void, context: *mut std::ffi::c_void, work: extern "C" fn(*mut std::ffi::c_void));
}

/// UIKit is touched only from `apply`, queued on the main queue: a UIKit call made while GPUI
/// renders can call back into the app while its entities are leased.
fn schedule(s: &mut State) {
    if !s.scheduled {
        s.scheduled = true;
        unsafe { dispatch_async_f(&_dispatch_main_q, std::ptr::null_mut(), apply) };
    }
}

extern "C" fn apply(_: *mut std::ffi::c_void) {
    let alerts = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.scheduled = false;
        let State { menus, buttons, .. } = &mut *s;
        for (key, model) in menus.iter() {
            let button = buttons.entry(key.clone()).or_insert_with(|| unsafe {
                let view: *mut Object = msg_send![class!(UIButton), buttonWithType: 0isize];
                let _: *mut Object = msg_send![view, retain];
                let _: () = msg_send![view, setShowsMenuAsPrimaryAction: YES];
                let _: () = msg_send![view, setAccessibilityLabel: ns_string(&model.label)];
                let _: () = msg_send![view, setHidden: YES];
                let window = key_window();
                if !window.is_null() {
                    let _: () = msg_send![window, addSubview: view];
                }
                Button { view, entries: vec![], frame: CGRect { x: 0., y: 0., w: 0., h: 0. } }
            });
            if button.entries != model.entries {
                let m = menu(key, "", std::ptr::null_mut(), &model.entries, 0);
                unsafe {
                    let _: () = msg_send![button.view, setMenu: m];
                }
                button.entries = model.entries.clone();
            }
            unsafe {
                let hidden: BOOL = msg_send![button.view, isHidden];
                match model.frame {
                    Some(frame) => {
                        if button.frame != frame {
                            let _: () = msg_send![button.view, setFrame: frame];
                            button.frame = frame;
                        }
                        if hidden == YES {
                            let _: () = msg_send![button.view, setHidden: NO];
                            // A sheet or a page drawn after the button keeps it under nothing GPUI draws.
                            let window = key_window();
                            if !window.is_null() {
                                let _: () = msg_send![window, bringSubviewToFront: button.view];
                            }
                        }
                    }
                    None if hidden == NO => {
                        let _: () = msg_send![button.view, setHidden: YES];
                    }
                    None => {}
                }
            }
        }
        std::mem::take(&mut s.alerts)
    });
    for alert in alerts {
        present(alert);
    }
}

/// Start reporting picks; the app reads the receiver on its own executor.
pub fn start() -> UnboundedReceiver<Picked> {
    let (tx, rx) = unbounded();
    STATE.with(|s| s.borrow_mut().sender = Some(tx));
    rx
}

fn send(picked: Picked) {
    log::info!("wheel-ios: native pick {}: {}", picked.key, picked.id);
    STATE.with(|s| {
        if let Some(tx) = &s.borrow().sender {
            let _ = tx.unbounded_send(picked);
        }
    });
}

fn ns_string(text: &str) -> *mut Object {
    let text = CString::new(text.replace('\0', "")).unwrap_or_default();
    unsafe { msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()] }
}

fn ns_array(items: &[*mut Object]) -> *mut Object {
    unsafe { msg_send![class!(NSArray), arrayWithObjects: items.as_ptr() count: items.len()] }
}

fn key_window() -> *mut Object {
    unsafe {
        let app: *mut Object = msg_send![class!(UIApplication), sharedApplication];
        msg_send![app, keyWindow]
    }
}

/// The UIMenu for `entries`; each action reports `key` and its id.
fn menu(key: &str, title: &str, image: *mut Object, entries: &[Entry], options: usize) -> *mut Object {
    let children: Vec<*mut Object> = entries.iter().map(|e| element(key, e)).collect();
    unsafe {
        let none: *mut Object = std::ptr::null_mut();
        msg_send![class!(UIMenu), menuWithTitle: ns_string(title) image: image identifier: none options: options children: ns_array(&children)]
    }
}

/// UIMenuOptions: drawn inline between dividers, one choice among its children.
const INLINE: usize = 1;
const SINGLE_SELECTION: usize = 1 << 5;
/// UIMenuElementAttributes.
const DISABLED: usize = 1;
const DESTRUCTIVE: usize = 1 << 1;

fn element(key: &str, e: &Entry) -> *mut Object {
    if e.inline {
        return menu(key, "", std::ptr::null_mut(), &e.children, INLINE);
    }
    unsafe {
        let image: *mut Object = match &e.symbol {
            Some(symbol) => msg_send![class!(UIImage), systemImageNamed: ns_string(symbol)],
            None => std::ptr::null_mut(),
        };
        if !e.children.is_empty() {
            return menu(key, &e.title, image, &e.children, if e.single { SINGLE_SELECTION } else { 0 });
        }
        let (key, id) = (key.to_owned(), e.id.clone());
        let handler = ConcreteBlock::new(move |_action: *mut Object| send(Picked { key: key.clone(), id: id.clone(), text: None })).copy();
        let none: *mut Object = std::ptr::null_mut();
        let action: *mut Object = msg_send![class!(UIAction), actionWithTitle: ns_string(&e.title) image: image identifier: none handler: &*handler];
        let attributes = if e.enabled { 0 } else { DISABLED } | if e.destructive { DESTRUCTIVE } else { 0 };
        let _: () = msg_send![action, setAttributes: attributes];
        if e.checked {
            let _: () = msg_send![action, setState: 1isize];
        }
        action
    }
}

/// Give menu `key` its entries for this frame.
pub fn set_menu(key: &str, label: &str, entries: Vec<Entry>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let model = s.menus.entry(key.to_owned()).or_insert_with(|| Model { label: label.to_owned(), entries: vec![], frame: None });
        if model.entries != entries {
            model.entries = entries;
            schedule(&mut s);
        }
    });
}

/// Lay menu `key`'s button over `bounds` (window points); called from the element's paint.
pub fn place(key: &str, x: f32, y: f32, w: f32, h: f32) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(model) = s.menus.get_mut(key) {
            model.frame = Some(CGRect { x: x as f64, y: y as f64, w: w as f64, h: h as f64 });
            schedule(&mut s);
        }
    });
}

/// At a frame's start: no menu is placed yet; one this frame does not place hides.
pub fn begin_frame() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        for model in s.menus.values_mut() {
            model.frame = None;
        }
        schedule(&mut s);
    });
}

/// One alert button: its id, its title, and its UIAlertAction style (0 default, 1 cancel, 2 destructive).
pub struct AlertButton<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub style: isize,
}

/// A UIAlertController over the window: an action sheet, or with `field` an alert holding a text
/// field with that placeholder. A press reports `key`, the button's id and the field's text.
pub fn alert(key: &str, title: &str, message: &str, sheet: bool, field: Option<&str>, buttons: &[AlertButton]) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.alerts.push(Alert {
            key: key.to_owned(),
            title: title.to_owned(),
            message: message.to_owned(),
            sheet,
            field: field.map(str::to_owned),
            buttons: buttons.iter().map(|b| (b.id.to_owned(), b.title.to_owned(), b.style)).collect(),
        });
        schedule(&mut s);
    });
}

fn present(alert: Alert) {
    let Alert { key, title, message, sheet, field, buttons } = alert;
    unsafe {
        let controller: *mut Object = msg_send![class!(UIAlertController), alertControllerWithTitle: ns_string(&title) message: if message.is_empty() { std::ptr::null_mut() } else { ns_string(&message) } preferredStyle: if sheet { 0isize } else { 1isize }];
        if let Some(placeholder) = field {
            let configure = ConcreteBlock::new(move |text_field: *mut Object| {
                let _: () = msg_send![text_field, setPlaceholder: ns_string(&placeholder)];
                // No capitals, no corrections, the URL keyboard.
                let _: () = msg_send![text_field, setAutocapitalizationType: 0isize];
                let _: () = msg_send![text_field, setAutocorrectionType: 1isize];
                let _: () = msg_send![text_field, setKeyboardType: 3isize];
            })
            .copy();
            let _: () = msg_send![controller, addTextFieldWithConfigurationHandler: &*configure];
        }
        let held = controller as usize;
        for (id, button_title, style) in buttons {
            let key = key.clone();
            let handler = ConcreteBlock::new(move |_action: *mut Object| {
                let controller = held as *mut Object;
                let fields: *mut Object = msg_send![controller, textFields];
                let count: usize = if fields.is_null() { 0 } else { msg_send![fields, count] };
                let text = (count > 0).then(|| {
                    let field: *mut Object = msg_send![fields, objectAtIndex: 0usize];
                    let text: *mut Object = msg_send![field, text];
                    if text.is_null() {
                        String::new()
                    } else {
                        let utf8: *const std::os::raw::c_char = msg_send![text, UTF8String];
                        std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned()
                    }
                });
                send(Picked { key: key.clone(), id: id.clone(), text });
            })
            .copy();
            let action: *mut Object = msg_send![class!(UIAlertAction), actionWithTitle: ns_string(&button_title) style: style handler: &*handler];
            let _: () = msg_send![controller, addAction: action];
        }
        let window = key_window();
        if window.is_null() {
            return;
        }
        let mut presenter: *mut Object = msg_send![window, rootViewController];
        // Present over whatever the root already presents.
        loop {
            let above: *mut Object = msg_send![presenter, presentedViewController];
            if above.is_null() {
                break;
            }
            presenter = above;
        }
        let none: *mut Object = std::ptr::null_mut();
        let _: () = msg_send![presenter, presentViewController: controller animated: YES completion: none];
    }
}

unsafe impl objc::Encode for CGRect {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{CGRect={CGPoint=dd}{CGSize=dd}}") }
    }
}
