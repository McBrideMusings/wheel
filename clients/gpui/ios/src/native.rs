//! UIKit's own menus and alerts, for the controls SwiftUI draws with them (`Menu`,
//! `confirmationDialog`, `alert` with a text field). A menu lives on a transparent UIButton laid
//! over the GPUI element that shows it, so a finger's tap opens the real UIMenu where the element
//! is; a long-press menu (`contextMenu`) is a UIContextMenuInteraction on the window that finds the
//! element under the finger among the frames paint laid, so taps and pans still reach GPUI; an
//! alert is a UIAlertController over the window. What the person picks comes back to the app as a
//! `Picked` on the channel `start` returns.
use block::ConcreteBlock;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use objc::declare::ClassDecl;
use objc::runtime::{BOOL, Class, NO, Object, Sel, YES};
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
    /// Opened by a long press on the element (the interaction), not by a tap on a button.
    context: bool,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UIEdgeInsets {
    top: f64,
    left: f64,
    bottom: f64,
    right: f64,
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
    /// The field's placeholder, its starting text, and whether it takes a URL.
    field: Option<(String, String, bool)>,
    buttons: Vec<(String, String, isize)>,
}

#[derive(Default)]
struct State {
    sender: Option<UnboundedSender<Picked>>,
    menus: HashMap<String, Model>,
    buttons: HashMap<String, Button>,
    alerts: Vec<Alert>,
    scheduled: bool,
    /// The window's context-menu delegate, kept alive here as the interaction holds it weakly.
    context_delegate: Option<*mut Object>,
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
        let State { menus, buttons, context_delegate, .. } = &mut *s;
        if context_delegate.is_none() && menus.values().any(|m| m.context) {
            *context_delegate = install_context_menus();
        }
        for (key, model) in menus.iter().filter(|(_, m)| !m.context) {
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
    crate::web::apply();
}

/// Start reporting picks; the app reads the receiver on its own executor.
pub fn start() -> UnboundedReceiver<Picked> {
    let (tx, rx) = unbounded();
    STATE.with(|s| s.borrow_mut().sender = Some(tx));
    rx
}

/// A pick the app's own drawing made, routed as a native one is (`Phone::on_picked`).
pub fn picked_here(key: &str, id: &str) {
    send(Picked { key: key.to_owned(), id: id.to_owned(), text: None });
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

/// Give menu `key` its entries for this frame: a tap on its element opens it.
pub fn set_menu(key: &str, label: &str, entries: Vec<Entry>) {
    describe(key, label, entries, false);
}

/// Give long-press menu `key` its entries for this frame: holding a finger on its element opens it.
pub fn set_context_menu(key: &str, label: &str, entries: Vec<Entry>) {
    describe(key, label, entries, true);
}

fn describe(key: &str, label: &str, entries: Vec<Entry>, context: bool) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let model = s.menus.entry(key.to_owned()).or_insert_with(|| Model { label: label.to_owned(), entries: vec![], frame: None, context });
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

/// An alert's text field: its placeholder, the text it starts with, and whether it takes a URL
/// (the URL keyboard) or words (capitalized as a sentence).
pub struct Field<'a> {
    pub placeholder: &'a str,
    pub text: &'a str,
    pub url: bool,
}

/// A UIAlertController over the window: an action sheet, or with `field` an alert holding a text
/// field. A press reports `key`, the button's id and the field's text.
pub fn alert(key: &str, title: &str, message: &str, sheet: bool, field: Option<Field>, buttons: &[AlertButton]) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.alerts.push(Alert {
            key: key.to_owned(),
            title: title.to_owned(),
            message: message.to_owned(),
            sheet,
            field: field.map(|f| (f.placeholder.to_owned(), f.text.to_owned(), f.url)),
            buttons: buttons.iter().map(|b| (b.id.to_owned(), b.title.to_owned(), b.style)).collect(),
        });
        schedule(&mut s);
    });
}

fn present(alert: Alert) {
    let Alert { key, title, message, sheet, field, buttons } = alert;
    unsafe {
        let controller: *mut Object = msg_send![class!(UIAlertController), alertControllerWithTitle: ns_string(&title) message: if message.is_empty() { std::ptr::null_mut() } else { ns_string(&message) } preferredStyle: if sheet { 0isize } else { 1isize }];
        if let Some((placeholder, text, url)) = field {
            let configure = ConcreteBlock::new(move |text_field: *mut Object| {
                let _: () = msg_send![text_field, setPlaceholder: ns_string(&placeholder)];
                let _: () = msg_send![text_field, setText: ns_string(&text)];
                let _: () = msg_send![text_field, setClearButtonMode: 1isize];
                if url {
                    // No capitals, no corrections, the URL keyboard.
                    let _: () = msg_send![text_field, setAutocapitalizationType: 0isize];
                    let _: () = msg_send![text_field, setAutocorrectionType: 1isize];
                    let _: () = msg_send![text_field, setKeyboardType: 3isize];
                } else {
                    let _: () = msg_send![text_field, setAutocapitalizationType: 2isize];
                }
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

/// The long-press menus' interaction on the window, and its delegate.
fn install_context_menus() -> Option<*mut Object> {
    let window = key_window();
    if window.is_null() {
        return None;
    }
    unsafe {
        let delegate: *mut Object = msg_send![context_delegate_class(), new];
        let interaction: *mut Object = msg_send![class!(UIContextMenuInteraction), alloc];
        let interaction: *mut Object = msg_send![interaction, initWithDelegate: delegate];
        let _: () = msg_send![window, addInteraction: interaction];
        Some(delegate)
    }
}

fn context_delegate_class() -> &'static Class {
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        let mut decl = ClassDecl::new("WheelContextMenuDelegate", class!(NSObject)).expect("the class is registered once");
        unsafe {
            decl.add_method(sel!(contextMenuInteraction:configurationForMenuAtLocation:), configuration_at as extern "C" fn(&Object, Sel, *mut Object, CGPoint) -> *mut Object);
            decl.add_method(sel!(contextMenuInteraction:previewForHighlightingMenuWithConfiguration:), preview_for as extern "C" fn(&Object, Sel, *mut Object, *mut Object) -> *mut Object);
            decl.add_method(sel!(contextMenuInteraction:previewForDismissingMenuWithConfiguration:), preview_for as extern "C" fn(&Object, Sel, *mut Object, *mut Object) -> *mut Object);
        }
        decl.register();
    });
    Class::get("WheelContextMenuDelegate").expect("registered above")
}

/// What a hold at (`x`, `y`) opens, asked of the delegate as UIKit asks it, logged, and `item`
/// picked from it; a check's hook.
pub fn probe_hold(x: f64, y: f64, item: Option<&str>) {
    let Some(delegate) = STATE.with(|s| s.borrow().context_delegate) else {
        log::info!("wheel-ios: hold probe: no long-press menu installed");
        return;
    };
    unsafe {
        let none: *mut Object = std::ptr::null_mut();
        let configuration: *mut Object = msg_send![delegate, contextMenuInteraction: none configurationForMenuAtLocation: CGPoint { x, y }];
        if configuration.is_null() {
            log::info!("wheel-ios: hold probe at {x},{y}: no menu");
            return;
        }
        let preview: *mut Object = msg_send![delegate, contextMenuInteraction: none previewForHighlightingMenuWithConfiguration: configuration];
        let view: *mut Object = if preview.is_null() { none } else { msg_send![preview, view] };
        let snapshot = !view.is_null() && { let class: *const Class = msg_send![view, class]; (*class).name() != "UIView" };
        log::info!("wheel-ios: hold probe at {x},{y}: a menu, preview {}, snapshot {snapshot}", !preview.is_null());
    }
    if let (Some(item), Some((key, _))) = (item, context_at(CGPoint { x, y })) {
        send(Picked { key, id: item.to_owned(), text: None });
    }
}

/// The long-press menu whose element paint laid under `at`.
fn context_at(at: CGPoint) -> Option<(String, Vec<Entry>)> {
    STATE.with(|s| {
        let s = s.try_borrow().ok()?;
        s.menus
            .iter()
            .filter(|(_, m)| m.context)
            .find(|(_, m)| m.frame.is_some_and(|f| at.x >= f.x && at.x < f.x + f.w && at.y >= f.y && at.y < f.y + f.h))
            .map(|(key, m)| (key.clone(), m.entries.clone()))
    })
}

fn context_frame(key: &str) -> Option<CGRect> {
    STATE.with(|s| s.try_borrow().ok()?.menus.get(key).and_then(|m| m.frame))
}

extern "C" fn configuration_at(_: &Object, _: Sel, _interaction: *mut Object, at: CGPoint) -> *mut Object {
    let Some((key, entries)) = context_at(at) else { return std::ptr::null_mut() };
    log::info!("wheel-ios: long press opens {key}");
    let provider_key = key.clone();
    let provider = ConcreteBlock::new(move |_suggested: *mut Object| -> *mut Object { menu(&provider_key, "", std::ptr::null_mut(), &entries, 0) }).copy();
    unsafe {
        let none: *mut Object = std::ptr::null_mut();
        msg_send![class!(UIContextMenuConfiguration), configurationWithIdentifier: ns_string(&key) previewProvider: none actionProvider: &*provider]
    }
}

/// The element the menu is for, lifted out of the window as a rounded snapshot.
extern "C" fn preview_for(_: &Object, _: Sel, _interaction: *mut Object, configuration: *mut Object) -> *mut Object {
    unsafe {
        let identifier: *mut Object = msg_send![configuration, identifier];
        if identifier.is_null() {
            return std::ptr::null_mut();
        }
        let utf8: *const std::os::raw::c_char = msg_send![identifier, UTF8String];
        let key = std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned();
        let window = key_window();
        let Some(frame) = context_frame(&key).filter(|_| !window.is_null()) else { return std::ptr::null_mut() };
        let zero = UIEdgeInsets { top: 0., left: 0., bottom: 0., right: 0. };
        let mut view: *mut Object = msg_send![window, resizableSnapshotViewFromRect: frame afterScreenUpdates: NO withCapInsets: zero];
        if view.is_null() {
            let blank: *mut Object = msg_send![class!(UIView), alloc];
            view = msg_send![blank, initWithFrame: frame];
            let _: *mut Object = msg_send![view, autorelease];
        }
        let _: () = msg_send![view, setFrame: CGRect { x: 0., y: 0., w: frame.w, h: frame.h }];
        let parameters: *mut Object = msg_send![class!(UIPreviewParameters), new];
        let _: *mut Object = msg_send![parameters, autorelease];
        let path: *mut Object = msg_send![class!(UIBezierPath), bezierPathWithRoundedRect: CGRect { x: 0., y: 0., w: frame.w, h: frame.h } cornerRadius: 12f64];
        let _: () = msg_send![parameters, setVisiblePath: path];
        let target: *mut Object = msg_send![class!(UIPreviewTarget), alloc];
        let target: *mut Object = msg_send![target, initWithContainer: window center: CGPoint { x: frame.x + frame.w / 2., y: frame.y + frame.h / 2. }];
        let _: *mut Object = msg_send![target, autorelease];
        let preview: *mut Object = msg_send![class!(UITargetedPreview), alloc];
        let preview: *mut Object = msg_send![preview, initWithView: view parameters: parameters target: target];
        msg_send![preview, autorelease]
    }
}

unsafe impl objc::Encode for CGPoint {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{CGPoint=dd}") }
    }
}

unsafe impl objc::Encode for UIEdgeInsets {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{UIEdgeInsets=dddd}") }
    }
}

unsafe impl objc::Encode for CGRect {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{CGRect={CGPoint=dd}{CGSize=dd}}") }
    }
}

thread_local! {
    /// The QR scanner on screen: its controller and its capture session.
    static SCAN: RefCell<Option<(usize, usize)>> = const { RefCell::new(None) };
}

/// A camera sheet over the window that reports the first QR code it reads as the pick
/// `qr`/`code` with the code as its text, or says why it cannot read one.
pub fn scan_qr() {
    unsafe {
        let controller: *mut Object = msg_send![class!(UIViewController), new];
        let view: *mut Object = msg_send![controller, view];
        let black: *mut Object = msg_send![class!(UIColor), blackColor];
        let _: () = msg_send![view, setBackgroundColor: black];
        let mut session: *mut Object = std::ptr::null_mut();
        match capture(view) {
            Ok(made) => session = made,
            Err(why) => say_in(view, why),
        }
        SCAN.with(|s| *s.borrow_mut() = Some((controller as usize, session as usize)));
        present_over(controller);
        if !session.is_null() {
            // startRunning blocks until the camera runs.
            let held = session as usize;
            std::thread::spawn(move || {
                let _: () = msg_send![held as *mut Object, startRunning];
            });
        }
    }
}

/// A capture session reading QR codes, its preview filling `view`.
unsafe fn capture(view: *mut Object) -> Result<*mut Object, &'static str> {
    unsafe {
        let video = ns_string("vide");
        // 1 restricted, 2 denied; not yet asked (0) asks when the input is made.
        let status: isize = msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: video];
        if status == 1 || status == 2 {
            return Err("Camera access is off. Paste the code instead.");
        }
        let device: *mut Object = msg_send![class!(AVCaptureDevice), defaultDeviceWithMediaType: video];
        if device.is_null() {
            return Err("No camera here. Paste the code instead.");
        }
        let none: *mut Object = std::ptr::null_mut();
        let input: *mut Object = msg_send![class!(AVCaptureDeviceInput), deviceInputWithDevice: device error: none];
        let session: *mut Object = msg_send![class!(AVCaptureSession), new];
        let can: BOOL = if input.is_null() { NO } else { msg_send![session, canAddInput: input] };
        if can == NO {
            return Err("No camera here. Paste the code instead.");
        }
        let _: () = msg_send![session, addInput: input];
        let output: *mut Object = msg_send![class!(AVCaptureMetadataOutput), new];
        let can: BOOL = msg_send![session, canAddOutput: output];
        if can == NO {
            return Err("No camera here. Paste the code instead.");
        }
        let _: () = msg_send![session, addOutput: output];
        let delegate: *mut Object = msg_send![qr_delegate_class(), new];
        let main = &raw const _dispatch_main_q;
        let _: () = msg_send![output, setMetadataObjectsDelegate: delegate queue: main];
        let qr = ns_string("org.iso.QRCode");
        let types: *mut Object = msg_send![class!(NSArray), arrayWithObject: qr];
        let _: () = msg_send![output, setMetadataObjectTypes: types];
        let preview: *mut Object = msg_send![class!(AVCaptureVideoPreviewLayer), layerWithSession: session];
        let bounds: CGRect = msg_send![key_window(), bounds];
        let _: () = msg_send![preview, setFrame: bounds];
        let _: () = msg_send![preview, setVideoGravity: ns_string("AVLayerVideoGravityResizeAspectFill")];
        let layer: *mut Object = msg_send![view, layer];
        let _: () = msg_send![layer, addSublayer: preview];
        Ok(session)
    }
}

/// A line of white text in the middle of `view`.
unsafe fn say_in(view: *mut Object, text: &str) {
    log::info!("wheel-ios: qr scanner: {text}");
    unsafe {
        let label: *mut Object = msg_send![class!(UILabel), new];
        let _: () = msg_send![label, setText: ns_string(text)];
        let white: *mut Object = msg_send![class!(UIColor), whiteColor];
        let _: () = msg_send![label, setTextColor: white];
        let _: () = msg_send![label, setNumberOfLines: 0isize];
        let _: () = msg_send![label, setTextAlignment: 1isize];
        let bounds: CGRect = msg_send![key_window(), bounds];
        let inset = CGRect { x: 24., y: 0., w: bounds.w - 48., h: bounds.h * 0.8 };
        let _: () = msg_send![label, setFrame: inset];
        let _: () = msg_send![view, addSubview: label];
    }
}

fn qr_delegate_class() -> &'static Class {
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        let mut decl = ClassDecl::new("WheelQRDelegate", class!(NSObject)).expect("the class is registered once");
        unsafe {
            decl.add_method(sel!(captureOutput:didOutputMetadataObjects:fromConnection:), qr_read as extern "C" fn(&Object, Sel, *mut Object, *mut Object, *mut Object));
        }
        decl.register();
    });
    Class::get("WheelQRDelegate").expect("registered above")
}

/// The scanner read codes: the first one is the answer, and the sheet goes.
extern "C" fn qr_read(_: &Object, _: Sel, _: *mut Object, objects: *mut Object, _: *mut Object) {
    let Some((controller, session)) = SCAN.with(|s| s.borrow_mut().take()) else { return };
    unsafe {
        let count: usize = if objects.is_null() { 0 } else { msg_send![objects, count] };
        if count == 0 {
            SCAN.with(|s| *s.borrow_mut() = Some((controller, session)));
            return;
        }
        let first: *mut Object = msg_send![objects, objectAtIndex: 0usize];
        let text: *mut Object = msg_send![first, stringValue];
        if text.is_null() {
            SCAN.with(|s| *s.borrow_mut() = Some((controller, session)));
            return;
        }
        let utf8: *const std::os::raw::c_char = msg_send![text, UTF8String];
        let code = std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned();
        let held = session;
        std::thread::spawn(move || {
            let _: () = msg_send![held as *mut Object, stopRunning];
        });
        let none: *mut Object = std::ptr::null_mut();
        let _: () = msg_send![controller as *mut Object, dismissViewControllerAnimated: YES completion: none];
        send(Picked { key: "qr".into(), id: "code".into(), text: Some(code) });
    }
}

/// Present `controller` over whatever the window's root already presents.
unsafe fn present_over(controller: *mut Object) {
    let window = key_window();
    if window.is_null() {
        return;
    }
    unsafe {
        let mut presenter: *mut Object = msg_send![window, rootViewController];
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
