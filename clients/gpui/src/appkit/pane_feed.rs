//! A fed pane's page (ADR-0083): its pictures with what was held on it, and the clicks and keys
//! a watcher sends it. Everything goes to the page's own view: no focus moves and nothing
//! touches the OS pointer or keyboard. Everything runs on the main thread.
use super::{capture, film, keys::Keys, main_thread};
use objc2::{Message as _, rc::Retained};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSView, NSWindow};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use wheel_gpui_core::native::FeedFrame;
use wheel_proto::FeedEvent;
use wheel_webkit::{Hold, Pointer, WKWebView, feed_key, feed_pointer};

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// Set while a password field takes the keyboard, in this app or another.
    fn IsSecureEventInputEnabled() -> u8;
}

pub struct Fed {
    view: Retained<WKWebView>,
    /// Keeps the page drawing while the pane is fed, on screen or not.
    hold: Rc<RefCell<Option<Hold>>>,
    ended: Rc<Cell<bool>>,
    /// The last picture's width in pixels, which a watcher's points are in.
    width: Rc<Cell<usize>>,
    /// The keys and buttons the watcher holds down, and where its pointer is.
    keys: Vec<String>,
    buttons: Vec<String>,
    at: (f64, f64),
}

impl Fed {
    pub fn begin(view: Retained<WKWebView>) -> Self {
        let hold: Rc<RefCell<Option<Hold>>> = Rc::default();
        let ended: Rc<Cell<bool>> = Rc::default();
        let (slot, over) = (hold.clone(), ended.clone());
        capture::hold(&view, Box::new(move |held| {
            if !over.get() {
                *slot.borrow_mut() = Some(held);
            }
        }));
        Self { view, hold, ended, width: Rc::default(), keys: vec![], buttons: vec![], at: (0., 0.) }
    }

    pub fn shows(&self, view: &WKWebView) -> bool {
        std::ptr::eq(&*self.view, view)
    }

    /// Put the page where it draws, now that its pane was shown or hidden.
    pub fn settle(&self) {
        capture::settle(&self.view);
    }

    pub fn frame(&self, keys: Rc<Keys>, done: Box<dyn FnOnce(Result<FeedFrame, String>)>) {
        let view = self.view.clone();
        let width = self.width.clone();
        self.settle();
        // A second hold, so the picture is taken once WebKit knows the page is shown.
        capture::hold(&self.view, Box::new(move |held| {
            let points = view.bounds().size.width;
            let pointer = pointer(&view);
            let buttons = if pointer.is_some() { buttons_down() } else { vec![] };
            let keys = keys_down(&view, &keys);
            let shown = view.retain();
            film::raw(&shown, move |r| {
                drop(held);
                done(r.map(|(bgra, w, h, cost)| {
                    width.set(w);
                    let scale = w as f64 / points.max(1.);
                    let pointer = pointer.map(|(x, y)| ((x * scale).round() as u32, (y * scale).round() as u32));
                    FeedFrame { bgra, width: w, height: h, pointer, buttons, keys, cost }
                }));
            });
        }));
    }

    pub fn input(&mut self, events: &[FeedEvent]) -> Result<(), String> {
        if self.width.get() == 0 {
            return Err("no picture of the pane has been taken yet".into());
        }
        let scale = self.view.bounds().size.width / self.width.get() as f64;
        for event in events {
            let at = (event.x * scale, event.y * scale);
            let button = match event.button.as_deref() {
                None | Some("left") => "left",
                Some("right") => "right",
                Some("middle") => "middle",
                Some(_) => return Err("button must be left, right or middle".into()),
            };
            match event.kind.as_str() {
                "move" => self.point(at, Pointer::Move, None)?,
                "down" => self.point(at, Pointer::Down, Some(button))?,
                "up" => self.point(at, Pointer::Up, Some(button))?,
                "click" => {
                    self.point(at, Pointer::Move, None)?;
                    self.point(at, Pointer::Down, Some(button))?;
                    self.point(at, Pointer::Up, Some(button))?;
                }
                "key" => {
                    let key = event.key.as_deref().ok_or("a key event names no key")?;
                    let down = match event.press.as_deref() {
                        None => None,
                        Some("down") => Some(true),
                        Some("up") => Some(false),
                        Some(_) => return Err("press must be down or up".into()),
                    };
                    feed_key(&self.view, key, down, &self.keys)?;
                    match down {
                        Some(true) if !self.keys.iter().any(|k| k == key) => self.keys.push(key.to_owned()),
                        Some(false) => self.keys.retain(|k| k != key),
                        _ => {}
                    }
                }
                _ => return Err("type must be move, down, up, click or key".into()),
            }
        }
        Ok(())
    }

    fn point(&mut self, at: (f64, f64), what: Pointer, button: Option<&str>) -> Result<(), String> {
        self.at = at;
        // A move with a button held is a drag of that button.
        let button = button.map(str::to_owned).or_else(|| self.buttons.last().cloned());
        feed_pointer(&self.view, at.0, at.1, what, button.as_deref(), &self.keys)?;
        match (what, button) {
            (Pointer::Down, Some(b)) => self.buttons.push(b),
            (Pointer::Up, Some(b)) => self.buttons.retain(|held| *held != b),
            _ => {}
        }
        Ok(())
    }
}

/// The feed is over: the page is left with nothing held by the watcher.
impl Drop for Fed {
    fn drop(&mut self) {
        self.ended.set(true);
        for button in std::mem::take(&mut self.buttons) {
            let _ = feed_pointer(&self.view, self.at.0, self.at.1, Pointer::Up, Some(&button), &[]);
        }
        let mut keys = std::mem::take(&mut self.keys);
        while let Some(key) = keys.pop() {
            let _ = feed_key(&self.view, &key, Some(false), &keys);
        }
        self.hold.borrow_mut().take();
    }
}

/// The person's pointer in the view's points from its top left, when this view's window is the
/// one under it.
fn pointer(view: &WKWebView) -> Option<(f64, f64)> {
    let window = view.window().filter(|w| w.isVisible())?;
    if NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(NSEvent::mouseLocation(), 0, main_thread()) != window.windowNumber() {
        return None;
    }
    let at = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
    let bounds = view.bounds().size;
    let y = if view.isFlipped() { at.y } else { bounds.height - at.y };
    (at.x >= 0. && y >= 0. && at.x < bounds.width && y < bounds.height).then_some((at.x, y))
}

fn buttons_down() -> Vec<&'static str> {
    let down = NSEvent::pressedMouseButtons();
    [(1, "left"), (2, "right"), (4, "middle")].into_iter().filter(|(bit, _)| down & bit != 0).map(|(_, name)| name).collect()
}

/// The keys the person holds, only while the keyboard is in this pane's page and no password is
/// being typed: typing anywhere else never enters a feed.
fn keys_down(view: &WKWebView, keys: &Keys) -> Vec<String> {
    let mut held = keys.held();
    let inside = view
        .window()
        .filter(|w| w.isKeyWindow())
        .and_then(|w| w.firstResponder())
        .and_then(|r| r.downcast::<NSView>().ok())
        .is_some_and(|r| r.isDescendantOf(view));
    // SAFETY: a Carbon query with no arguments.
    if !inside || unsafe { IsSecureEventInputEnabled() } != 0 {
        return vec![];
    }
    let flags = NSEvent::modifierFlags_class();
    for (flag, name) in [(NSEventModifierFlags::Shift, "Shift"), (NSEventModifierFlags::Control, "Control"), (NSEventModifierFlags::Option, "Alt"), (NSEventModifierFlags::Command, "Meta")] {
        if flags.contains(flag) {
            held.push(name.to_owned());
        }
    }
    // A label is one header line with the keys split by commas.
    held.retain(|k| k != "," && k.chars().all(|c| c.is_ascii_graphic()));
    held
}
