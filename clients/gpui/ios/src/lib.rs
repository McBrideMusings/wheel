//! The iPhone app drawn by GPUI. The UIKit host (`host/main.m`) calls [`wheel_ios_start`] once its
//! scene connects.
#![cfg(target_os = "ios")]
// objc 0.2's msg_send! checks a `cargo-clippy` feature this crate does not declare.
#![allow(unexpected_cfgs)]

mod app;
mod demo;
mod home;
mod pair;
mod plugin;
mod space;
mod symbols;

use std::time::Duration;

/// What the launch environment asks for. With no `WHEEL_IOS_SCREEN` the app opens: home, or the
/// space `WHEEL_IOS_SPACE` names, or the space holding pane `WHEEL_IOS_PANE`. `WHEEL_IOS_PAIR`
/// pairs with the wheeld whose code (`wheel remote pair`) it is and keeps it; `WHEEL_IOS_URL`
/// (`ws://host:port/ws`) with `WHEEL_IOS_TOKEN` adds a local listener for this launch.
/// `WHEEL_IOS_SCREEN=text_input` opens the text input lab, and `WHEEL_IOS_TYPE=<text>` then types
/// `<text>` into its field through UIKit.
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
            app::open(cx, start, env("WHEEL_IOS_PAIR"), local)
        }
        other => log::error!("wheel-ios: no screen named {other}"),
    });
}

/// Types `text` the way the software keyboard does: `insertText:` on the first responder, reached
/// through UIKit's responder chain (`sendAction:to:nil` passes the sender as the argument).
fn type_into_first_responder(text: &str) -> bool {
    use objc::runtime::{BOOL, NO, Object};
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let text = std::ffi::CString::new(text).unwrap_or_default();
        let string: *mut Object = msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()];
        let app: *mut Object = msg_send![class!(UIApplication), sharedApplication];
        let nil: *mut Object = std::ptr::null_mut();
        let sent: BOOL =
            msg_send![app, sendAction: sel!(insertText:) to: nil from: string forEvent: nil];
        sent != NO
    }
}

/// How long the self-test waits for UIKit to make the backed field first responder.
const FOCUS_SETTLE: Duration = Duration::from_millis(1500);
