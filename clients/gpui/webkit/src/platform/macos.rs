//! The AppKit half of the web host: synthetic mouse and key events, PNG encoding through NSImage,
//! the system opener, the transparent page background and the GPU-process watchdog.
use crate::pages::{Pages, drive, evaluate_apart, evaluate_text, literal};
use crate::main_thread;
use block2::{DynBlock, RcBlock};
use dispatch2::{DispatchObject as _, DispatchQueue, DispatchRetained, DispatchSource, DispatchTime, _dispatch_source_type_timer};
use objc2::{MainThreadOnly, msg_send, rc::Retained, runtime::NSObjectProtocol, sel};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSEvent, NSEventModifierFlags, NSEventType, NSModalResponse, NSModalResponseOK, NSOpenPanel, NSWorkspace};
use objc2_uniform_type_identifiers::UTType;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSPoint, NSProcessInfo, NSRect, NSString, NSURL};
pub use objc2_web_kit::WKWebView;
use objc2_web_kit::{WKNavigationAction, WKOpenPanelParameters, WKWebViewConfiguration};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    rc::Weak,
};
use wheel_gpui_core::{chat_links::Held, file_chooser};

pub type Slot = objc2_app_kit::NSView;
pub type Image = objc2_app_kit::NSImage;

thread_local! {
    /// GPU processes WebKit gave up on that this app stopped, so every window's pages reload once.
    static ABANDONED: RefCell<BTreeSet<i32>> = RefCell::default();
}

/// The pid of `view`'s web content process (`gpu` false) or GPU process (`gpu` true), from
/// WKWebView's private `_webProcessIdentifier` and `_gpuProcessIdentifier`; 0 when it has none
/// or this WebKit lacks the getter.
pub fn process_id(view: &WKWebView, gpu: bool) -> i32 {
    let selector = if gpu { sel!(_gpuProcessIdentifier) } else { sel!(_webProcessIdentifier) };
    if !view.respondsToSelector(selector) {
        return 0;
    }
    // SAFETY: both are `- (pid_t)` getters with no arguments, checked present above.
    unsafe { if gpu { msg_send![view, _gpuProcessIdentifier] } else { msg_send![view, _webProcessIdentifier] } }
}

/// A pane's WKWebView. WebKit counts a page in a window other windows cover as hidden: its
/// `requestAnimationFrame` stops and a snapshot draws no WebGL or canvas animation. A pane the
/// grid shows is shown, so the private `_setWindowOcclusionDetectionEnabled:` is turned off; it is
/// read when the view joins a window, so it is set before the view goes in its slot.
pub fn pane_view(configuration: &WKWebViewConfiguration) -> Retained<WKWebView> {
    let view = unsafe { WKWebView::initWithFrame_configuration(WKWebView::alloc(main_thread()), NSRect::ZERO, configuration) };
    if view.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:)) {
        // SAFETY: a `- (void)_setWindowOcclusionDetectionEnabled:(BOOL)` setter, checked present above.
        let _: () = unsafe { msg_send![&*view, _setWindowOcclusionDetectionEnabled: false] };
    }
    // GPUI makes a full-screen window's title bar opaque, and WebKit then pushes a page that reaches under it down and paints a strip over the gap.
    if view.respondsToSelector(sel!(_setAutomaticallyAdjustsContentInsets:)) {
        // SAFETY: a `- (void)_setAutomaticallyAdjustsContentInsets:(BOOL)` setter, checked present above.
        let _: () = unsafe { msg_send![&*view, _setAutomaticallyAdjustsContentInsets: false] };
    }
    view
}

/// One of the lists WebKit keeps private on `parameters`; empty when this WebKit has no such getter.
fn accepted(parameters: &WKOpenPanelParameters, selector: objc2::runtime::Sel) -> Vec<String> {
    if !parameters.respondsToSelector(selector) {
        return vec![];
    }
    // SAFETY: each selector passed here is an `NSArray<NSString *> *` getter with no arguments, checked present above.
    let list: Retained<NSArray<NSString>> = unsafe { msg_send![parameters, performSelector: selector] };
    list.to_vec().iter().map(|s| s.to_string()).collect()
}

thread_local! {
    /// The chooser open for each view, by the view's address.
    static CHOOSERS: RefCell<HashMap<usize, Retained<NSOpenPanel>>> = RefCell::default();
}

/// Cancel the chooser a page going away has open: nothing would take what the person picked.
pub fn dismiss_chooser(view: &WKWebView) {
    // Taken out first: cancelling answers the page, whose completion looks here again.
    if let Some(panel) = CHOOSERS.with_borrow_mut(|c| c.remove(&std::ptr::from_ref(view).addr())) {
        // SAFETY: the panel's own Cancel, which takes any sender.
        unsafe { panel.cancel(None) };
    }
}

/// The system's identifier for a MIME type; none for one it would only make a name up for.
fn identifier(mime: &str) -> Option<String> {
    // SAFETY: a UTType lookup, safe on any thread.
    let kind = unsafe { UTType::typeWithMIMEType(&NSString::from_str(mime)) }?;
    // SAFETY: a property read.
    let name = unsafe { kind.identifier() }.to_string();
    (!name.starts_with("dyn.")).then_some(name)
}

/// The system open panel for a page's `<input type="file">`, as a sheet on the window showing
/// `view`. `handler` is called exactly once: with what the person picked, or nil for none.
/// A page no window shows gets none, the see-through windows that take pictures included. A hidden app (a check) shows no panel and answers with the
/// files of `WHEEL_CHOOSER_PICKS` (`:` between them), or none.
pub fn choose_files(view: &WKWebView, parameters: &WKOpenPanelParameters, handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>, log: impl FnOnce(String)) {
    let mtm = main_thread();
    let types = file_chooser::allowed_types(
        &accepted(parameters, sel!(_acceptedMIMETypes)),
        &accepted(parameters, sel!(_acceptedFileExtensions)),
        &accepted(parameters, sel!(_allowedFileExtensions)),
        identifier,
    );
    let panel = NSOpenPanel::openPanel(mtm);
    // SAFETY: plain property reads of the parameters WebKit passed.
    let (multiple, folders) = unsafe { (parameters.allowsMultipleSelection(), parameters.allowsDirectories()) };
    panel.setCanChooseFiles(!folders);
    panel.setCanChooseDirectories(folders);
    panel.setAllowsMultipleSelection(multiple);
    if !types.is_empty() {
        let names: Vec<_> = types.iter().map(|t| NSString::from_str(t)).collect();
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&names)));
    }
    log(format!("file chooser: multiple {multiple}, folders {folders}, types {}", if types.is_empty() { "any".into() } else { types.join(" ") }));
    if crate::is_hidden() {
        let picks: Vec<Retained<NSURL>> = std::env::var("WHEEL_CHOOSER_PICKS")
            .unwrap_or_default()
            .split(':')
            .filter(|p| !p.is_empty())
            .map(|p| NSURL::fileURLWithPath(&NSString::from_str(p)))
            .collect();
        let urls = NSArray::from_retained_slice(&picks);
        return handler.call((if picks.is_empty() { std::ptr::null_mut() } else { Retained::as_ptr(&urls).cast_mut() },));
    }
    let Some(window) = view.window().filter(|w| w.isVisible() && w.alphaValue() > 0. && !view.isHiddenOrHasHiddenAncestor()) else {
        return handler.call((std::ptr::null_mut(),));
    };
    let handler = handler.copy();
    let held = panel.clone();
    let key = std::ptr::from_ref(view).addr();
    CHOOSERS.with_borrow_mut(|c| c.insert(key, panel.clone()));
    let done = RcBlock::new(move |response: NSModalResponse| {
        CHOOSERS.with_borrow_mut(|c| c.remove(&key));
        if response == NSModalResponseOK {
            let urls = held.URLs();
            handler.call((Retained::as_ptr(&urls).cast_mut(),));
        } else {
            handler.call((std::ptr::null_mut(),));
        }
    });
    panel.beginSheetModalForWindow_completionHandler(&window, &done);
}

/// Whether `pid` is a running WebKit GPU process, so a pid reused by another program is never stopped.
fn is_gpu_process(pid: i32) -> bool {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    n > 0 && path[..n as usize].ends_with(b"/com.apple.WebKit.GPU")
}

/// The GPU processes WebKit last named for the pages, and the timer that looks again.
#[derive(Default)]
pub struct GpuWatch {
    gpu: RefCell<BTreeSet<i32>>,
    source: RefCell<Option<DispatchRetained<DispatchSource>>>,
}

impl Drop for GpuWatch {
    /// A resumed dispatch source runs until cancelled, whoever still holds it.
    fn drop(&mut self) {
        if let Some(source) = self.source.take() {
            source.cancel();
        }
    }
}

impl GpuWatch {
    /// Look at WebKit's GPU process every 5 s. WebKit tells the app nothing when it gives up on an
    /// unresponsive GPU process, and when its own signal to stop it is refused the process runs on
    /// while every page that drew through it stays blank (wheel-awdd).
    pub fn start(&self, pages: Weak<Pages>) {
        let tick = RcBlock::new(move || {
            if let Some(pages) = pages.upgrade() {
                pages.check_gpu();
            }
        });
        // SAFETY: a timer source on the main queue, where `Pages` lives; dispatch copies the block.
        let source = unsafe { DispatchSource::new(&raw const _dispatch_source_type_timer as *mut _, 0, 0, Some(DispatchQueue::main())) };
        const SECOND: u64 = 1_000_000_000;
        source.set_timer(DispatchTime::NOW, 5 * SECOND, SECOND);
        unsafe { source.set_event_handler_with_block(RcBlock::as_ptr(&tick)) };
        source.resume();
        *self.source.borrow_mut() = Some(source);
    }

    /// A GPU process the pages drew through that none names any more and that still runs was
    /// given up on by WebKit: stop it. The pid of one that was given up on, for the pages to load again.
    /// One that crashed needs nothing; WebKit reconnects its pages.
    pub fn check(&self, views: &[Retained<WKWebView>]) -> Option<i32> {
        let now: BTreeSet<i32> = views.iter().map(|v| process_id(v, true)).filter(|&pid| pid > 0).collect();
        let was = self.gpu.replace(now.clone());
        let mut lost = None;
        for &pid in was.difference(&now) {
            if is_gpu_process(pid) && unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
                eprintln!("wheel-gpui: WebKit gave up on its GPU process {pid}, which still ran; stopped it");
                ABANDONED.with_borrow_mut(|a| a.insert(pid));
            }
            if ABANDONED.with_borrow(|a| a.contains(&pid)) {
                lost = Some(pid);
            }
        }
        lost
    }
}

/// Whether `view` or a view under it is the window's first responder.
pub fn focused(first_responder: Option<&Slot>, view: &WKWebView) -> bool {
    let view: &Slot = view;
    first_responder.is_some_and(|r| std::ptr::eq(r, view) || r.isDescendantOf(view))
}

/// Hand a link nobody's page handles to whatever on this Mac opens it.
pub fn open_url(target: &NSURL) {
    NSWorkspace::sharedWorkspace().openURL(target);
}

/// See-through, so a page whose CSS sets no background shows what the plugin page draws under it.
pub fn make_transparent(view: &WKWebView) {
    let no: Retained<NSNumber> = NSNumber::new_bool(false);
    unsafe { objc2_foundation::NSObjectNSKeyValueCoding::setValue_forKey(&**view as &objc2_foundation::NSObject, Some(&no), &NSString::from_str("drawsBackground")) };
    unsafe { view.setUnderPageBackgroundColor(Some(&NSColor::clearColor())) };
}


/// `image` as a PNG, keeping its pixels (a Retina snapshot stays Retina).
pub fn image_png(image: &Image) -> Option<Vec<u8>> {
    let tiff = image.TIFFRepresentation()?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff)?;
    // SAFETY: an empty properties dictionary is what the PNG encoder accepts.
    unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }.map(|d| d.to_vec())
}

/// `view` drawn by AppKit, as a PNG: a view showing no page, which WebKit may never snapshot.
pub fn cached_png(view: &Slot) -> Option<Vec<u8>> {
    let rep = view.bitmapImageRepForCachingDisplayInRect(view.bounds())?;
    view.cacheDisplayInRect_toBitmapImageRep(view.bounds(), &rep);
    unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }.map(|d| d.to_vec())
}

/// The keys held when `action` was asked for.
pub fn held_of(action: &WKNavigationAction) -> Held {
    let flags = unsafe { action.modifierFlags() };
    Held {
        command: flags.contains(NSEventModifierFlags::Command),
        shift: flags.contains(NSEventModifierFlags::Shift),
        option: flags.contains(NSEventModifierFlags::Option),
        control: flags.contains(NSEventModifierFlags::Control),
    }
}

/// What `drive.js`'s `target`, `focus` and `scroll` answer: where to aim, or why not.
fn drive_reply(reply: Result<Option<String>, String>) -> Result<Value, String> {
    let text = reply?.ok_or("the page gave no answer")?;
    let value: Value = serde_json::from_str(&text).map_err(|e| format!("the page's answer is not JSON: {e}"))?;
    match value["error"].as_str() {
        Some(code) => Err(format!("{code}: {}", value["message"].as_str().unwrap_or_default())),
        None => Ok(value),
    }
}

/// A browser pane's act (`click`, `type`, `set`, `key`, `scroll`). The page finds the element and
/// says where it is; the mouse and key events go to the web view as the AppKit events a person's
/// hardware makes, so the page sees them as trusted.
pub fn act(action: &str, request: Value, view: Retained<WKWebView>, done: Box<dyn FnOnce(Result<String, String>)>) {
    let id = request["id"].as_str().map(str::to_owned);
    let reply = {
        let (element, action) = (id.clone().unwrap_or_default(), action.to_owned());
        move |detail: String| json!({"element": element, "action": action, "detail": detail}).to_string()
    };
    let text = request["text"].as_str().unwrap_or_default().to_owned();
    match (action, id) {
        ("click" | "type" | "set", None) => done(Err(format!("{action} needs an element"))),
        ("click", Some(id)) => evaluate_text(&view.clone(), &drive(&format!("target({})", literal(&id))), move |r| {
            done(drive_reply(r).and_then(|v| {
                let (x, y) = (v["point"][0].as_f64().unwrap_or(0.), v["point"][1].as_f64().unwrap_or(0.));
                click_at(&view, x, y)?;
                Ok(reply(format!("clicked at {x:.0},{y:.0}")))
            }))
        }),
        ("type" | "set", Some(id)) => {
            let replace = action == "set";
            evaluate_text(&view.clone(), &drive(&format!("focus({}, {replace})", literal(&id))), move |r| {
                match drive_reply(r) {
                    Err(e) => return done(Err(e)),
                    Ok(v) if v["focused"] != true => return done(Err(format!("{id} took no focus; it is not a field"))),
                    Ok(_) => {}
                }
                let clear = replace && text.is_empty();
                let detail = reply(format!("{} {} characters", if replace { "set" } else { "typed" }, text.chars().count()));
                let keys = if clear { 1 } else { text.chars().count() };
                let send = move |view: &WKWebView| if clear { press(view, "Backspace") } else { text.chars().try_for_each(|ch| type_char(view, ch)) };
                after_keys(view, keys, send, Box::new(move |r| done(r.map(|()| detail))));
            });
        }
        ("key", id) => {
            let Some(key) = request["key"].as_str().map(str::to_owned) else { return done(Err("key needs a key".into())) };
            let detail = reply("pressed".into());
            let press_it = move |view: Retained<WKWebView>, done: Box<dyn FnOnce(Result<String, String>)>| {
                after_keys(view, 1, move |view| press(view, &key), Box::new(move |r| done(r.map(|()| detail))));
            };
            match id {
                Some(id) => evaluate_text(&view.clone(), &drive(&format!("focus({}, false)", literal(&id))), move |r| {
                    match drive_reply(r) {
                        Ok(_) => press_it(view, done),
                        Err(e) => done(Err(e)),
                    }
                }),
                None => press_it(view, done),
            }
        }
        (_, id) => {
            let (dx, dy) = (request["dx"].as_f64().unwrap_or(0.), request["dy"].as_f64().unwrap_or(0.));
            let target = id.as_deref().map_or("null".into(), literal);
            evaluate_text(&view, &drive(&format!("scroll({target}, {dx}, {dy})")), move |r| {
                done(drive_reply(r).map(|v| reply(format!("scrolled to {},{}", v["scrolled"][0], v["scrolled"][1]))))
            });
        }
    }
}

/// Run `send`, which gives `view` `keys` key presses, and call `done` once the page has heard each one
/// released. AppKit's calls return before WebKit has handed the page the keys, so an answer sent then
/// lets the next command read a field half typed.
fn after_keys(view: Retained<WKWebView>, keys: usize, send: impl FnOnce(&WKWebView) -> Result<(), String> + 'static, done: Box<dyn FnOnce(Result<(), String>)>) {
    if keys == 0 {
        return done(send(&view));
    }
    // The 5 s only ends a wait on a page that keeps the releases to itself.
    let listen = format!(
        "window.wheelKeys = new Promise(done => {{ let left = {keys}; const end = how => {{ removeEventListener('keyup', heard, true); done(how); }}; const heard = e => {{ if (e.isTrusted && !--left) end('taken'); }}; addEventListener('keyup', heard, true); setTimeout(end, 5000, 'unheard'); }});"
    );
    evaluate_apart(&view.clone(), &listen, move |listening| {
        if let Err(e) = listening.and_then(|_| send(&view)) {
            return done(Err(e));
        }
        evaluate_apart(&view, "return await window.wheelKeys;", move |heard| {
            done(match heard {
                Ok(Some(how)) if how == "unheard" => Err("the keys were sent, but the page did not say it took them within 5 s".into()),
                // A key that loads another page ends the script with the page it was listening in.
                _ => Ok(()),
            })
        });
    });
}

/// A left click at viewport point `(x, y)`: move, press, release, as AppKit events to the web view.
fn click_at(view: &WKWebView, x: f64, y: f64) -> Result<(), String> {
    let height = view.bounds().size.height;
    let at = view.convertPoint_toView(NSPoint::new(x, if view.isFlipped() { y } else { height - y }), None);
    let number = view.window().map_or(0, |w| w.windowNumber());
    for (kind, pressure) in [(NSEventType::MouseMoved, 0.), (NSEventType::LeftMouseDown, 1.), (NSEventType::LeftMouseUp, 0.)] {
        let time = NSProcessInfo::processInfo().systemUptime();
        let clicks = if kind == NSEventType::MouseMoved { 0 } else { 1 };
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(kind, at, NSEventModifierFlags::empty(), time, number, None, 0, clicks, pressure)
            .ok_or("AppKit made no mouse event")?;
        match kind {
            NSEventType::MouseMoved => view.mouseMoved(&event),
            NSEventType::LeftMouseDown => view.mouseDown(&event),
            _ => view.mouseUp(&event),
        }
    }
    Ok(())
}

/// The US-layout virtual key code of `ch`, which the page reads as `keyCode`.
fn key_code(ch: char) -> u16 {
    const ROWS: [(&str, [u16; 10]); 3] = [
        ("qwertyuiop", [12, 13, 14, 15, 17, 16, 32, 34, 31, 35]),
        ("asdfghjkl", [0, 1, 2, 3, 5, 4, 38, 40, 37, 0]),
        ("zxcvbnm", [6, 7, 8, 9, 11, 45, 46, 0, 0, 0]),
    ];
    let lower = ch.to_ascii_lowercase();
    for (letters, codes) in ROWS {
        if let Some(i) = letters.find(lower) {
            return codes[i];
        }
    }
    match lower {
        '1' => 18, '2' => 19, '3' => 20, '4' => 21, '5' => 23, '6' => 22, '7' => 26, '8' => 28, '9' => 25, '0' => 29,
        ' ' => 49, '-' => 27, '=' => 24, '[' => 33, ']' => 30, ';' => 41, '\'' => 39, ',' => 43, '.' => 47, '/' => 44, '`' => 50,
        _ => 0,
    }
}

/// One character typed into the focused element: a key down and a key up with the character.
fn type_char(view: &WKWebView, ch: char) -> Result<(), String> {
    let shift = if ch.is_ascii_uppercase() { NSEventModifierFlags::Shift } else { NSEventModifierFlags::empty() };
    key_events(view, &ch.to_string(), key_code(ch), shift)
}

/// A named key, with `cmd+`, `ctrl+`, `alt+` and `shift+` in front: `Enter`, `Tab`, `Escape`, `Backspace`, `Delete`, an arrow, `Home`, `End`, `PageUp`, `PageDown`, `Space` or a single character.
fn press(view: &WKWebView, key: &str) -> Result<(), String> {
    let (characters, code, flags) = key_of(key)?;
    key_events(view, &characters, code, flags)
}

/// The characters, key code and modifiers [`press`] types for `key`.
fn key_of(key: &str) -> Result<(String, u16, NSEventModifierFlags), String> {
    let mut flags = NSEventModifierFlags::empty();
    let mut name = key;
    while let Some((prefix, rest)) = name.split_once('+').filter(|(_, rest)| !rest.is_empty()) {
        flags |= match prefix.to_ascii_lowercase().as_str() {
            "cmd" | "meta" | "command" => NSEventModifierFlags::Command,
            "ctrl" | "control" => NSEventModifierFlags::Control,
            "alt" | "option" => NSEventModifierFlags::Option,
            "shift" => NSEventModifierFlags::Shift,
            other => return Err(format!("unknown modifier {other} in {key}")),
        };
        name = rest;
    }
    let pad = NSEventModifierFlags::Function | NSEventModifierFlags::NumericPad;
    let (characters, code, flags) = match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => ("\r".to_owned(), 36, flags),
        "tab" => ("\t".to_owned(), 48, flags),
        "escape" | "esc" => ("\u{1b}".to_owned(), 53, flags),
        "backspace" => ("\u{7f}".to_owned(), 51, flags),
        "space" => (" ".to_owned(), 49, flags),
        "delete" => ("\u{f728}".to_owned(), 117, flags | NSEventModifierFlags::Function),
        "up" | "arrowup" => ("\u{f700}".to_owned(), 126, flags | pad),
        "down" | "arrowdown" => ("\u{f701}".to_owned(), 125, flags | pad),
        "left" | "arrowleft" => ("\u{f702}".to_owned(), 123, flags | pad),
        "right" | "arrowright" => ("\u{f703}".to_owned(), 124, flags | pad),
        "home" => ("\u{f729}".to_owned(), 115, flags | pad),
        "end" => ("\u{f72b}".to_owned(), 119, flags | pad),
        "pageup" => ("\u{f72c}".to_owned(), 116, flags | pad),
        "pagedown" => ("\u{f72d}".to_owned(), 121, flags | pad),
        single if single.chars().count() == 1 => (name.to_owned(), key_code(name.chars().next().unwrap_or(' ')), flags),
        _ => return Err("unknown key".into()),
    };
    Ok((characters, code, flags))
}

/// The modifier `name` is on its own, with its key code.
fn modifier(name: &str) -> Option<(NSEventModifierFlags, u16)> {
    Some(match name.to_ascii_lowercase().as_str() {
        "shift" => (NSEventModifierFlags::Shift, 56),
        "control" | "ctrl" => (NSEventModifierFlags::Control, 59),
        "alt" | "option" => (NSEventModifierFlags::Option, 58),
        "meta" | "cmd" | "command" => (NSEventModifierFlags::Command, 55),
        _ => return None,
    })
}

fn modifiers_of(held: &[String]) -> NSEventModifierFlags {
    held.iter().filter_map(|k| modifier(k)).fold(NSEventModifierFlags::empty(), |all, (flag, _)| all | flag)
}

/// One key event to the web view: `down` or up for one half, None for a press and release.
/// `held` names the keys a feed already holds down, whose modifiers this event carries. The
/// error never names the key: what a feed types is not written to a log.
pub fn feed_key(view: &WKWebView, key: &str, down: Option<bool>, held: &[String]) -> Result<(), String> {
    let Some(down) = down else {
        let (characters, code, flags) = key_of(key)?;
        return key_events(view, &characters, code, flags | modifiers_of(held));
    };
    let number = view.window().map_or(0, |w| w.windowNumber());
    let time = NSProcessInfo::processInfo().systemUptime();
    let (kind, characters, code, flags) = match modifier(key) {
        Some((flag, code)) => {
            let others = modifiers_of(held) & !flag;
            (NSEventType::FlagsChanged, String::new(), code, if down { others | flag } else { others })
        }
        None => {
            let (characters, code, flags) = key_of(key)?;
            (if down { NSEventType::KeyDown } else { NSEventType::KeyUp }, characters, code, flags | modifiers_of(held))
        }
    };
    let text = NSString::from_str(&characters);
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(kind, NSPoint::ZERO, flags, time, number, None, &text, &text, false, code)
        .ok_or("AppKit made no key event")?;
    sent_to_page(&event);
    match kind {
        NSEventType::FlagsChanged => view.flagsChanged(&event),
        NSEventType::KeyDown => view.keyDown(&event),
        _ => view.keyUp(&event),
    }
    Ok(())
}

thread_local! {
    /// The key events sent straight to a page, newest last.
    static SENT: std::cell::RefCell<std::collections::VecDeque<Retained<NSEvent>>> = Default::default();
}

fn sent_to_page(event: &Retained<NSEvent>) {
    SENT.with_borrow_mut(|sent| {
        sent.push_back(event.clone());
        if sent.len() > 64 {
            sent.pop_front();
        }
    });
}

/// Whether `event` is a key event this crate gave to a page and the app sees again: WebKit sends a
/// key the page did not use to the app, whose first responder is whatever the person is typing
/// into. The app's key monitor drops it.
pub fn is_sent_to_page(event: &NSEvent) -> bool {
    SENT.with_borrow(|sent| sent.iter().any(|e| std::ptr::eq::<NSEvent>(&**e, event)))
}

/// What a feed's pointer event does.
#[derive(Clone, Copy, PartialEq)]
pub enum Pointer {
    Move,
    Down,
    Up,
}

/// One pointer event to the web view at viewport point `(x, y)`. `button` is the one going down
/// or up, or for a move the one held (a drag); None moves with nothing held. No focus changes.
pub fn feed_pointer(view: &WKWebView, x: f64, y: f64, what: Pointer, button: Option<&str>, held: &[String]) -> Result<(), String> {
    use NSEventType as T;
    let kind = match (what, button) {
        (Pointer::Move, None) => T::MouseMoved,
        (Pointer::Move, Some("right")) => T::RightMouseDragged,
        (Pointer::Move, Some("middle")) => T::OtherMouseDragged,
        (Pointer::Move, Some(_)) => T::LeftMouseDragged,
        (Pointer::Down, Some("right")) => T::RightMouseDown,
        (Pointer::Down, Some("middle")) => T::OtherMouseDown,
        (Pointer::Down, _) => T::LeftMouseDown,
        (Pointer::Up, Some("right")) => T::RightMouseUp,
        (Pointer::Up, Some("middle")) => T::OtherMouseUp,
        (Pointer::Up, _) => T::LeftMouseUp,
    };
    let height = view.bounds().size.height;
    let at = view.convertPoint_toView(NSPoint::new(x, if view.isFlipped() { y } else { height - y }), None);
    let number = view.window().map_or(0, |w| w.windowNumber());
    let time = NSProcessInfo::processInfo().systemUptime();
    let clicks = if what == Pointer::Move { 0 } else { 1 };
    let pressure = if what == Pointer::Down { 1. } else { 0. };
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(kind, at, modifiers_of(held), time, number, None, 0, clicks, pressure)
        .ok_or("AppKit made no mouse event")?;
    match kind {
        T::MouseMoved => view.mouseMoved(&event),
        T::LeftMouseDragged => view.mouseDragged(&event),
        T::RightMouseDragged => view.rightMouseDragged(&event),
        T::OtherMouseDragged => view.otherMouseDragged(&event),
        T::LeftMouseDown => view.mouseDown(&event),
        T::RightMouseDown => view.rightMouseDown(&event),
        T::OtherMouseDown => view.otherMouseDown(&event),
        T::RightMouseUp => view.rightMouseUp(&event),
        T::OtherMouseUp => view.otherMouseUp(&event),
        _ => view.mouseUp(&event),
    }
    Ok(())
}

fn key_events(view: &WKWebView, characters: &str, code: u16, flags: NSEventModifierFlags) -> Result<(), String> {
    let number = view.window().map_or(0, |w| w.windowNumber());
    let text = NSString::from_str(characters);
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let time = NSProcessInfo::processInfo().systemUptime();
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(kind, NSPoint::ZERO, flags, time, number, None, &text, &text, false, code)
            .ok_or("AppKit made no key event")?;
        sent_to_page(&event);
        if kind == NSEventType::KeyDown { view.keyDown(&event) } else { view.keyUp(&event) }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_webkit_gpu_process_is_one_to_stop() {
        assert!(!is_gpu_process(std::process::id() as i32));
        assert!(!is_gpu_process(1));
        assert!(!is_gpu_process(0));
    }
}
