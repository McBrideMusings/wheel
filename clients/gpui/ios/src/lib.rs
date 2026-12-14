//! The iPhone app drawn by GPUI. The UIKit host (`host/main.m`) calls [`wheel_ios_start`] once its
//! scene connects.
#![cfg(target_os = "ios")]
// objc 0.2's msg_send! checks a `cargo-clippy` feature this crate does not declare.
#![allow(unexpected_cfgs)]

mod demo;
mod plugin;
mod symbols;

use std::time::Duration;

/// What the launch environment asks for. `WHEEL_IOS_SCREEN=text_input` opens the text input lab,
/// and `WHEEL_IOS_TYPE=<text>` then types `<text>` into its field through UIKit.
/// `WHEEL_IOS_SCREEN=plugin` shows plugin pane `WHEEL_IOS_PANE` of a wheeld: the one at
/// `WHEEL_IOS_URL` (`ws://host:port/ws`) with token `WHEEL_IOS_TOKEN`; else the one whose pairing
/// code (`wheel remote pair`) is `WHEEL_IOS_PAIR`, paired and kept; else the first one kept.
/// The pane is kept too, so a launch from the home screen, which sets no variables, shows it again;
/// with none kept it opens the text input lab.
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Starts the app. Called by the host from `scene:willConnectToSession:options:`, on the main thread.
#[unsafe(no_mangle)]
pub extern "C" fn wheel_ios_start() {
    gpui_ios::init_logging("com.piercemakes.wheel.gpui");
    let kept = plugin::kept_pane();
    let screen = env("WHEEL_IOS_SCREEN").unwrap_or_else(|| {
        if kept.is_some() { "plugin" } else { "text_input" }.into()
    });
    let typed = env("WHEEL_IOS_TYPE");
    log::info!("wheel-ios: starting screen {screen}");
    gpui_ios::launch(move |cx| match screen.as_str() {
        "text_input" => demo::open(cx, typed),
        "plugin" => match env("WHEEL_IOS_PANE").or(kept) {
            Some(pane) => {
                plugin::keep_pane(&pane);
                let server = match (env("WHEEL_IOS_URL"), env("WHEEL_IOS_TOKEN")) {
                    (Some(url), Some(token)) => plugin::Server::Local { url, token },
                    _ => match env("WHEEL_IOS_PAIR") {
                        Some(code) => plugin::Server::Pair(code),
                        None => plugin::Server::Kept,
                    },
                };
                plugin::open(cx, plugin::Target { server, pane })
            }
            None => log::error!("wheel-ios: the plugin screen needs WHEEL_IOS_PANE"),
        },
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
