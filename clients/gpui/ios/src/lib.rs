//! The iPhone app drawn by GPUI. The UIKit host (`host/main.m`) calls [`wheel_ios_start`] once its
//! scene connects.
#![cfg(target_os = "ios")]
// objc 0.2's msg_send! checks a `cargo-clippy` feature this crate does not declare.
#![allow(unexpected_cfgs)]

mod agent;
mod agent_settings;
mod agents_sheet;
mod app;
mod cards;
mod demo;
mod home;
mod native;
mod overview;
mod pair;
mod pane_menu;
mod picker;
mod folder;
mod files;
mod gear;
mod links;
mod motion;
mod plugin;
mod sheet;
mod space;
mod symbols;
mod tasks;
mod terminal;
mod tool_sheet;
mod web;

use std::time::Duration;

/// What the launch environment asks for. With no `WHEEL_IOS_SCREEN` the app opens: home, or the
/// space `WHEEL_IOS_SPACE` names, or the space holding pane `WHEEL_IOS_PANE`. `WHEEL_IOS_PAIR`
/// pairs with the wheeld whose code (`wheel remote pair`) it is and keeps it; `WHEEL_IOS_URL`
/// (`ws://host:port/ws`) with `WHEEL_IOS_TOKEN` adds a local listener for this launch.
/// `WHEEL_IOS_TYPE=<text>` types `<text>` through UIKit into the first terminal page or agent
/// composer the app opens, or with `WHEEL_IOS_SCREEN=text_input` into the text input lab's field.
/// `WHEEL_IOS_SEND` then sends the typed draft from the agent composer, as its round button does.
/// `WHEEL_IOS_SHEET=tasks` opens the tasks sheet over the first agent page the app shows, and
/// `WHEEL_IOS_SHEET=tool` the sheet of its last tool call; `settings` and `usage` open the sheets
/// behind its model pill and context ring; `artifact` opens its last artifact card's page;
/// `agents` opens home's agents sheet.
/// `WHEEL_IOS_MENU=info,panes` runs those ⋯ items (`pane_menu::run_item` ids: `info`, `panes`,
/// `split-right`, `close`, `kind-terminal`, …) on the first page the app shows; one that ends a shell
/// or an agent shows its confirmation; the pill's + items (`new-terminal`, `new-agent:<name>`, …) make a
/// pane beside it, and `tray` or `tray:<pane>` shows the backgrounded panes' page, that pane open in it;
/// on an empty pane `pick:<query>` types into its picker and `folder` or `folder:<path>` opens its folder sheet;
/// `overview` opens the session overview. `WHEEL_SLOW_ANIMATIONS=<n>` runs every animation `n` times slower (`motion.rs`). `WHEEL_IOS_HOLD=x,y[,item]` logs what a long press at that
/// point opens and picks `item` from it (`native::probe_hold`).
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Starts the app. Called by the host from `scene:willConnectToSession:options:`, on the main thread.
#[unsafe(no_mangle)]
pub extern "C" fn wheel_ios_start() {
    gpui_ios::init_logging("com.piercemakes.wheel.gpui");
    let screen = env("WHEEL_IOS_SCREEN").unwrap_or_else(|| "app".into());
    let typed = env("WHEEL_IOS_TYPE");
    log::info!("wheel-ios: starting screen {screen}");
    gpui_ios::launch(move |cx| match screen.as_str() {
        "text_input" => demo::open(cx, typed),
        "app" => {
            let start = app::Start { space: env("WHEEL_IOS_SPACE"), pane: env("WHEEL_IOS_PANE") };
            let local = env("WHEEL_IOS_URL").zip(env("WHEEL_IOS_TOKEN"));
            app::open(cx, start, typed, env("WHEEL_IOS_PAIR"), local)
        }
        other => log::error!("wheel-ios: no screen named {other}"),
    });
}

/// Types `text` the way the software keyboard does: `insertText:` on the first responder, reached
/// through UIKit's responder chain (`sendAction:to:nil` passes the sender as the argument). A
/// newline is the Return key, which UIKit delivers to a text field's delegate as
/// `textFieldShouldReturn:`, never as inserted text, and to a text view (a multi-line input) as an
/// inserted newline.
fn type_into_first_responder(text: &str) -> bool {
    use objc::runtime::{BOOL, NO, Object};
    use objc::{class, msg_send, sel, sel_impl};
    let mut sent = true;
    for (i, line) in text.split('\n').enumerate() {
        unsafe {
            let app: *mut Object = msg_send![class!(UIApplication), sharedApplication];
            if i > 0 {
                let window: *mut Object = msg_send![app, keyWindow];
                let field: *mut Object =
                    if window.is_null() { window } else { msg_send![window, firstResponder] };
                let delegate: *mut Object =
                    if field.is_null() { field } else { msg_send![field, delegate] };
                sent &= !delegate.is_null();
                let view: BOOL = if field.is_null() { NO } else { msg_send![field, isKindOfClass: class!(UITextView)] };
                if view != NO {
                    let string: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c"\n".as_ptr()];
                    let nil: *mut Object = std::ptr::null_mut();
                    let ok: BOOL = msg_send![app, sendAction: sel!(insertText:) to: nil from: string forEvent: nil];
                    sent &= ok != NO;
                } else if !delegate.is_null() {
                    let _: BOOL = msg_send![delegate, textFieldShouldReturn: field];
                }
            }
            if line.is_empty() {
                continue;
            }
            let line = std::ffi::CString::new(line).unwrap_or_default();
            let string: *mut Object =
                msg_send![class!(NSString), stringWithUTF8String: line.as_ptr()];
            let nil: *mut Object = std::ptr::null_mut();
            let ok: BOOL =
                msg_send![app, sendAction: sel!(insertText:) to: nil from: string forEvent: nil];
            sent &= ok != NO;
        }
    }
    sent
}

/// How long the self-test waits for UIKit to make the backed field first responder.
const FOCUS_SETTLE: Duration = Duration::from_millis(1500);
