//! Wheel's GPUI client: a window over wheeld, drawn in Rust.
pub use wheel_gpui_core::{applog, artifact_page, chat_links, command_palette, composer, conversations, crash_guard, daemon, debug, dictation, earlier, focus, footer, grid_drop, header, layout, link_chips, link_menu, markdown, menu, menubar, motion, native, pairing, pane_header, pane_mention, pane_menu, pane_picker, perms, popped, procs, racks, restart, running, server, servers, settings, sidebar, sound, speech_models, speech_settings, spoken, strip, switcher, tab_icons, toast_motion, toasts, transcript, tray, view_pins, voice, windows};
pub mod actions;
pub mod appkit;
pub mod browser;
pub mod directory;
pub mod main_menu;
pub mod keymap;
pub mod saved;
pub mod speech;
pub mod status;
pub use wheel_plugin_view::tooltip;
pub mod view;

use anyhow::Result;
use futures::StreamExt as _;
use gpui::{App, Bounds, KeyDownEvent, KeyBinding, KeystrokeEvent, NoAction, Window, WindowBounds, WindowOptions, point, prelude::*, px, size};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use std::{cell::RefCell, collections::HashMap, sync::atomic::{AtomicU32, Ordering}};
use wheel_proto::{ServerMsg, WindowCommand};

static WINDOWS: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// Every open window by id, for a window command or a debug request that names another window.
    static HANDLES: RefCell<HashMap<String, view::ClientWindow>> = RefCell::default();
    /// The app's one connection per wheeld, by `Endpoint::server()`, which every window showing
    /// that wheeld's sessions and the menu bar subscribe to (ADR-0057).
    static CONNECTIONS: RefCell<HashMap<String, daemon::Connection>> = RefCell::default();
}

/// The connection to `endpoint`'s wheeld, opened the first time anything asks for it.
pub fn connection(endpoint: &daemon::Endpoint) -> daemon::Connection {
    CONNECTIONS.with(|c| c.borrow_mut().entry(endpoint.server().to_owned()).or_insert_with(|| daemon::Connection::open(endpoint.clone())).clone())
}

/// Close the app's socket to `server`, a remote taken off the list or turned off, telling its
/// windows `why`. The connection stays, with every window on it, and dials again when the server
/// is listed and on again.
pub fn close_connection(server: &str, why: &str) {
    if let Some(connection) = CONNECTIONS.with(|c| c.borrow().get(server).cloned()) {
        connection.close(why.to_owned());
    }
}

/// The open window `id`, if it is open.
pub fn window_handle(id: &str) -> Option<view::ClientWindow> {
    HANDLES.with(|h| h.borrow().get(id).copied())
}

/// Every open window by id, main and little.
pub fn window_handles() -> Vec<(String, view::ClientWindow)> {
    HANDLES.with(|h| h.borrow().iter().map(|(id, w)| (id.clone(), *w)).collect())
}

/// Redraw every window but `except`, and the menu bar's popover: a space drag moved over or off
/// them, and the one under the pointer draws the bar, the outline and the chip.
pub fn refresh_other_windows(cx: &mut App, except: &str) {
    let except = except.to_owned();
    cx.defer(move |cx| {
        for (id, handle) in window_handles() {
            if id != except {
                let _ = handle.update(cx, |_, _, cx| cx.notify());
            }
        }
        if let Some(menu) = view::menu_bar() {
            menu.update(cx, |_, cx| cx.notify());
        }
    });
}

/// A window closed: it leaves the handles and the app's list of windows.
pub fn forget_window(id: &str) {
    HANDLES.with(|h| h.borrow_mut().remove(id));
    windows::with(|r| r.remove(id));
}

/// Whether any window shows `server`'s spaces.
pub fn window_shows(cx: &App, server: &str) -> bool {
    HANDLES.with(|h| h.borrow().values().any(|w| w.read(cx).is_ok_and(|c| c.server() == server)))
}

/// Redraw every open window after the app's list of windows changed under them: a little window
/// opened or closed, so its owner's tab, row and grid change.
#[track_caller]
pub fn refresh_windows(cx: &mut App) {
    let asker = std::panic::Location::caller();
    cx.defer(move |cx| {
        view::sidebar_view::dirty_all(cx);
        let handles: Vec<view::ClientWindow> = HANDLES.with(|h| h.borrow().values().copied().collect());
        for handle in handles {
            let _ = handle.update(cx, |_, _, cx| {
                let id = cx.entity_id();
                cx.notify_at(id, asker);
            });
        }
    });
}

/// The Dock icon's click runs `view::reopen`, a little window visible or not.
pub fn handle_dock(app: &gpui::Application) {
    app.on_reopen(view::reopen);
    appkit::reopen::install();
}

/// Set up before the first window opens: gpui-component's bindings and theme (its text inputs
/// draw from it) in the client's palette, and the hook that gives the composer's keys to the
/// client before the input's own bindings.
pub fn init(cx: &mut App) {
    // The view tests run on GPUI's deterministic scheduler, which the speech threads would wake.
    #[cfg(not(test))]
    speech::init(cx);
    wheel_plugin_view::init(cx);
    // Wheel is dark whatever the system appearance is: the light theme's caret is near-black on it.
    gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
    gpui_component::Theme::global_mut(cx).highlight_theme = std::sync::Arc::new(wheel_views::editor::highlight_theme());
    // Root binds Tab to the next focus stop; the client's keys read Tab themselves.
    cx.bind_keys([KeyBinding::new("tab", NoAction, Some("Root")), KeyBinding::new("shift-tab", NoAction, Some("Root"))]);
    cx.intercept_keystrokes(delete_line).detach();
    cx.intercept_keystrokes(composer_key).detach();
}

/// ⌘U deletes the line the caret is on, in every input: a composer, a field, a plugin page's
/// TextField, the files editor, the settings window.
fn delete_line(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let k = &event.keystroke;
    let command = gpui::Modifiers { platform: true, ..Default::default() };
    if k.key != "u" || k.modifiers != command || !window.context_stack().iter().any(|c| c.contains("Input")) {
        return;
    }
    // A ⌘U the person bound to a command runs that command alone.
    let bound = view::ClientWindow::client_of(window, cx)
        .zip(keymap::KeyChord::from_keystroke(k))
        .is_some_and(|(client, chord)| client.read(cx).keymap.action(&chord).is_some());
    if bound {
        return;
    }
    window.dispatch_action(Box::new(gpui_component::input::MoveEnd), cx);
    window.dispatch_action(Box::new(gpui_component::input::DeleteToBeginningOfLine), cx);
    cx.stop_propagation();
}

/// A keystroke in a window whose composer or field input is focused, before GPUI resolves it
/// against the input's bindings: the client's own handling of the key (the command list, the
/// queue, Return to send or commit, Escape, files pasted as chips, its commands) goes first, and
/// a key it takes goes no further. ⇧Return starts a new line in a composer, which the input leaves
/// unbound. Every other key is the input's: caret, selection, clipboard, undo, word and line
/// moves, IME.
fn composer_key(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let Some(client) = view::ClientWindow::client_of(window, cx) else { return };
    let Some(input) = client.read(cx).focused_input(window, cx) else { return };
    let composer = !client.read(cx).is_field_input(&input) && client.read(cx).plugin_field_input().as_ref() != Some(&input);
    let k = &event.keystroke;
    // GPUI's interceptor event has no repeat flag: the same key again with no key-up between
    // (the root's `on_key_up` clears it) is the platform's auto-repeat, as `isARepeat` is.
    let is_held = client.update(cx, |client, _| client.key_down.replace(k.clone()).as_ref() == Some(k));
    let down = KeyDownEvent { keystroke: k.clone(), is_held, prefer_character_input: false };
    if !composer {
        client.update(cx, |client, cx| client.catch_up_field(&input, cx));
    }
    // The keyboard is about to leave the input (the pane changed, an overlay opened; the next
    // frame moves it): the client takes the key and the input gets none.
    let leaving = client.read(cx).wanted_input().as_ref() != Some(&input);
    // A field opened over the composer this frame: its input takes the key, as it would with no input focused.
    if composer && leaving && client.read(cx).typing_in_field() {
        client.update(cx, |client, cx| {
            client.key_for_opening_field(&down, window, cx);
            cx.notify();
        });
        cx.stop_propagation();
        return;
    }
    if client.update(cx, |client, cx| {
        let handled = client.key(&down, cx);
        if handled {
            cx.notify();
        }
        handled
    }) || leaving {
        cx.stop_propagation();
    } else if composer && k.key == "enter" && k.modifiers.shift && !k.modifiers.platform && !k.modifiers.control {
        input.update(cx, |input, cx| input.replace("\n", window, cx));
        cx.stop_propagation();
    }
}

/// What kind of window to open: a main one, or a little one showing a single space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    Main,
    Little,
}

/// Open a client window over `connection_out` and give it its native pane host. `hidden` is
/// the test mode: the window is never shown, never key, and the application never activates.
/// The caller feeds the window the connection's events. `place` is where a restored window goes
/// (saved.rs); none, or one on a display that is not connected, opens it at its default place.
#[allow(clippy::too_many_arguments)]
pub fn create_window(
    cx: &mut App,
    connection_out: crate::daemon::Outbox,
    endpoint: daemon::Endpoint,
    prefer_session: Option<String>,
    prefer_space: Option<String>,
    hidden: bool,
    opening: Opening,
    place: Option<saved::Place>,
) -> Result<view::ClientWindow> {
    // The app's one server control, made by the first window or the menu bar.
    view::server::ensure(cx, endpoint.service.clone(), hidden);
    view::ensure_pairing_copy(cx);
    main_menu::install(cx);
    let window_id = format!("gpui-{}-{}", std::process::id(), WINDOWS.fetch_add(1, Ordering::Relaxed));
    let registered = window_id.clone();
    let little = opening == Opening::Little;
    // A little window opens at its own small size, centred, and shrinks no further than its minimum.
    let (mut bounds, min_size) = match opening {
        Opening::Main => (Bounds { origin: point(px(0.), px(0.)), size: size(px(1200.), px(720.)) }, None),
        Opening::Little => {
            let ((w, h), (mw, mh)) = (view::LITTLE_SIZE, view::LITTLE_MIN_SIZE);
            (Bounds::centered(None, size(px(w), px(h)), cx), Some(size(px(mw), px(mh))))
        }
    };
    // GPUI places a window from its display's own top left, so a saved place needs that display.
    let mut display_id = None;
    let mut fullscreen = false;
    if let Some(place) = &place {
        let displays: Vec<_> = cx.displays().iter().filter_map(|d| Some((d.uuid().ok()?.to_string(), (d.id(), d.bounds().size)))).collect();
        let mut frame = place.frame;
        if let Some((id, size)) = place.on(&displays) {
            display_id = Some(id);
            frame = place.fitted([size.width, size.height].map(f32::from));
        }
        let [x, y, w, h] = frame;
        if display_id.is_some() {
            bounds = Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
            // A hidden run never takes a screen over.
            fullscreen = place.fullscreen && !hidden;
        }
        let outcome = match (display_id.is_some(), place.fullscreen) {
            (false, _) => "missing, opened at the default place",
            (true, false) => "found, frame applied",
            (true, true) if fullscreen => "found, frame applied in full screen",
            (true, true) => "found, frame applied; a hidden run stays out of full screen",
        };
        eprintln!("wheel-gpui: window {window_id}: saved display {} {outcome}: {x} {y} {w} {h}", place.display);
    }
    // Reduce Motion is the app's, read and followed from the first window on.
    if !cx.has_global::<appkit::motion::ReduceMotion>() {
        appkit::motion::watch(cx);
    }
    // A window edge being dragged holds every window's terminal resizes until it is let go.
    if !cx.has_global::<appkit::live_resize::LiveResize>() {
        appkit::window::watch_lights();
        appkit::live_resize::watch(cx);
        // The terminal's own face, JetBrains Mono, as Ghostty bundles it.
        if let Err(e) = cx.text_system().add_fonts(view::terminal::fonts()) {
            eprintln!("terminal fonts: {e}");
        }
    }
    let window = view::ClientWindow::open(
        cx,
        WindowOptions {
            window_bounds: Some(if fullscreen { WindowBounds::Fullscreen(bounds) } else { WindowBounds::Windowed(bounds) }),
            display_id,
            window_min_size: min_size,
            focus: !hidden,
            show: !hidden,
            // The title row draws under a transparent title bar with the lights inside it (ADR-0061).
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: None }),
            ..Default::default()
        },
        |_, cx| new_client(cx, window_id, connection_out, endpoint, prefer_session, prefer_space, hidden, |client| client.win.little = little),
    )?;
    HANDLES.with(|h| h.borrow_mut().insert(registered.clone(), window));
    // The newest main window is the focused one until another is key (AppModel.newWindow brings it
    // front); a little window is never the one CLI commands act on.
    if opening == Opening::Main {
        windows::with(|r| r.focused = Some(registered.clone()));
    }
    let client = window.shown(cx)?;
    let held = window;
    window.update(cx, |_, window, cx| {
        // The focused window is the one that became key last (NSApp.keyWindow in the Swift app).
        // The window's first client lives as long as the window does.
        let id = registered.clone();
        cx.observe_window_activation(window, move |_, window, cx| {
            // A dictate chord held as the person switches away is never let go here.
            if !window.is_window_active()
                && let Ok(client) = held.shown(cx)
            {
                cx.defer(move |cx| client.update(cx, |c, _| c.talk_release()));
            }
            if window.is_window_active() {
                windows::with(|r| {
                    if r.get(&id).is_some() {
                        r.focused = Some(id.clone());
                    }
                });
                saved::save();
            }
        })
        .detach();
        window.on_window_should_close(cx, red_light);
    })?;
    if hidden {
        appkit::keys::never_active();
    }
    attach_host(cx, window, client, hidden)?;
    let _ = window.update(cx, |client, window, cx| {
        // What AppKit gave the window, beside the place asked for above.
        eprintln!("wheel-gpui: window {registered}: opened at {:?}", window.bounds());
        client.measure_place(window, cx)
    });
    Ok(window)
}

/// A client of `endpoint`'s wheeld for the window `window_id`, with no pane host yet. `setup` runs
/// before the client first records its window, so a little or parked one never records a main window.
fn new_client(
    cx: &mut App,
    window_id: String,
    connection_out: crate::daemon::Outbox,
    endpoint: daemon::Endpoint,
    prefer_session: Option<String>,
    prefer_space: Option<String>,
    hidden: bool,
    setup: impl FnOnce(&mut view::Client),
) -> gpui::Entity<view::Client> {
    let speech = speech::entity(cx);
    cx.new(|cx| {
        cx.on_release(|client: &mut view::Client, cx| client.shutdown(cx)).detach();
        // Speech is the app's: every window hears what it does, and redraws when it shows it.
        if let Some(speech) = &speech {
            cx.observe(speech, |client: &mut view::Client, speech, cx| {
                let s = speech.read(cx);
                if client.on_speech(&s.dictation, &s.voice, &s.manage) {
                    cx.notify();
                }
            })
            .detach();
        }
        cx.observe_global::<appkit::motion::ReduceMotion>(|client: &mut view::Client, cx| client.set_reduce_motion(appkit::motion::on(cx))).detach();
        cx.observe_global::<appkit::live_resize::LiveResize>(|client: &mut view::Client, cx| {
            client.set_live_resize(appkit::live_resize::on(cx));
            cx.notify();
        })
        .detach();
        let mut client = view::Client::new(native::Native::new(), hidden, window_id, connection_out, endpoint, prefer_session, prefer_space, cx.focus_handle());
        client.set_reduce_motion(appkit::motion::on(cx));
        // A window opened after a choice in Settings › Speech starts with that choice.
        if let Some(speech) = &speech {
            let s = speech.read(cx);
            client.on_speech(&s.dictation, &s.voice, &s.manage);
        }
        setup(&mut client);
        client.publish();
        directory::register_client(client.window_id(), client.server(), cx.weak_entity());
        client
    })
}

/// Give `client` its own pane host on `window`'s content view, and hear what the host says.
fn attach_host(cx: &mut App, window: view::ClientWindow, client: gpui::Entity<view::Client>, hidden: bool) -> Result<()> {
    // The pane host speaks first for a browser pane (its state, its reports) and when it answers a
    // daemon request the view relayed: those frames come through this channel.
    let (frames, mut incoming) = futures::channel::mpsc::unbounded::<wheel_gpui_core::native::Frame>();
    gpui::AnyWindowHandle::from(window).update(cx, |_, window, cx| -> Result<()> {
        let RawWindowHandle::AppKit(handle) = window.window_handle().map_err(|e| anyhow::anyhow!("{e:?}"))?.as_raw() else {
            anyhow::bail!("not an AppKit window")
        };
        client.update(cx, |client, cx| {
            client.native().set_host(appkit::pane_host::PaneHost::new(handle.ns_view.as_ptr(), frames, hidden), handle.ns_view.as_ptr());
            // Every move and resize is saved with the window (saved.rs).
            cx.observe_window_bounds(window, |client: &mut view::Client, window, cx| client.measure_place(window, cx)).detach();
        });
        Ok(())
    })??;
    let client = client.downgrade();
    cx.spawn(async move |cx| {
        while let Some(frame) = incoming.next().await {
            if client.update(cx, |client, cx| {
                client.on_native(frame, cx);
                cx.notify();
            }).is_err() {
                return;
            }
        }
    })
    .detach();
    Ok(())
}

/// How long the snapshot waits for the pane host to draw every native pane it asked for.
const NATIVE_RENDER_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// How long `/web/eval` waits for a page's script.
const EVAL_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The native views over the window (browser and web pages), each drawn by its WKWebView and
/// pasted over `frame` at its place, except where the window cuts it (a card over it, the
/// palette): the window's own drawing has only empty slots there. Answers each pane's outcome.
async fn paste_native_panes(window: view::ClientWindow, frame: &mut image::RgbaImage, cx: &mut gpui::AsyncApp) -> Result<serde_json::Value> {
    let (status, asked, width) = window.update(cx, |client, w, _| {
        let (status, asked) = client.render_native_for_snapshot();
        (status, asked, f32::from(w.viewport_size().width))
    })?;
    let scale = frame.width() as f32 / width.max(1.);
    let rect = |v: &serde_json::Value| -> Option<[f32; 4]> {
        let a = v.as_array()?;
        let n = |i: usize| a.get(i).and_then(|x| x.as_f64()).map(|x| x as f32 * scale);
        Some([n(0)?, n(1)?, n(2)?, n(3)?])
    };
    let overlay = rect(&status["overlay"]);
    let mut outcomes = serde_json::Map::new();
    // Every render was asked at once, so they share one deadline.
    let deadline = std::time::Instant::now() + NATIVE_RENDER_WAIT;
    let mut unanswered = vec![];
    for (pane, render) in asked {
        let Some((id, answer)) = render else {
            outcomes.insert(pane, serde_json::json!("not shown"));
            continue;
        };
        let timer = cx.background_executor().timer(deadline.saturating_duration_since(std::time::Instant::now()));
        let drawn: Result<Vec<u8>, String> = match futures::future::select(answer, timer).await {
            futures::future::Either::Left((Ok(result), _)) => result,
            futures::future::Either::Left((Err(_), _)) => Err("the render was dropped".into()),
            futures::future::Either::Right(_) => {
                unanswered.push(id);
                Err(format!("the pane host did not draw it within {}s", NATIVE_RENDER_WAIT.as_secs()))
            }
        };
        let entry = &status["panes"][pane.as_str()];
        let outcome = drawn.and_then(|png| {
            let at = rect(&entry["frame_top"]).ok_or("the pane host did not report where it is")?;
            let image = image::load_from_memory(&png).map_err(|e| format!("the picture was not a PNG ({e})"))?.to_rgba8();
            let (w, h) = (at[2].round().max(1.) as u32, at[3].round().max(1.) as u32);
            let image = if image.dimensions() == (w, h) { image } else { image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle) };
            let cuts: Vec<[f32; 4]> = entry["holes"].as_array().into_iter().flatten().filter_map(&rect).chain(overlay).collect();
            let alpha = entry["alpha"].as_f64().unwrap_or(1.) as f32;
            let (x0, y0) = (at[0].round() as i64, at[1].round() as i64);
            for (x, y, px) in image.enumerate_pixels() {
                let (fx, fy) = (x0 + i64::from(x), y0 + i64::from(y));
                if fx < 0 || fy < 0 || fx >= i64::from(frame.width()) || fy >= i64::from(frame.height()) {
                    continue;
                }
                let (cx_, cy_) = (fx as f32 + 0.5, fy as f32 + 0.5);
                if cuts.iter().any(|c| cx_ >= c[0] && cx_ < c[0] + c[2] && cy_ >= c[1] && cy_ < c[1] + c[3]) {
                    continue;
                }
                let a = f32::from(px[3]) / 255. * alpha;
                let under = frame.get_pixel_mut(fx as u32, fy as u32);
                for i in 0..3 {
                    under[i] = (f32::from(px[i]) * a + f32::from(under[i]) * (1. - a)).round() as u8;
                }
                under[3] = under[3].max((a * 255.).round() as u8);
            }
            Ok(())
        });
        outcomes.insert(pane, match outcome {
            Ok(()) => serde_json::json!("drawn"),
            Err(why) => serde_json::json!(why),
        });
    }
    if !unanswered.is_empty() {
        window.update(cx, |client, _, _| client.forget_snapshot_renders(&unanswered))?;
    }
    Ok(serde_json::Value::Object(outcomes))
}

/// Answer one debug request against `window`: the view runs the route, then a snapshot is drawn
/// with the view free again, the native views pasted in. Err when the window is gone.
pub async fn answer_debug(window: view::ClientWindow, request: &debug::Request, cx: &mut gpui::AsyncApp) -> Result<(String, serde_json::Value)> {
    if request.expired() {
        anyhow::bail!("the request's connection stopped waiting");
    }
    // `window=<id>` sends the request to another open window of this app.
    let window = match request.query.get("window") {
        Some(id) => window_handle(id).ok_or_else(|| anyhow::anyhow!("no window {id}"))?,
        None => window,
    };
    match window.update(cx, |client, _, cx| client.debug_request(request, cx))? {
        view::DebugAnswer::Done(status, mut body) => {
            if request.path == "/state" {
                body["loaded_servers"] = cx.update(|cx| {
                    let clients = window.shown(cx).into_iter().chain(window.others(cx));
                    serde_json::Value::Array(clients.map(|c| c.read(cx).loaded_json()).collect())
                });
            }
            Ok((status, body))
        }
        view::DebugAnswer::Keys(keys) => {
            let any: gpui::AnyWindowHandle = window.into();
            let taken = any.update(cx, |_, window, cx| keys.into_iter().map(|k| window.dispatch_keystroke(k, cx)).fold(false, |a, b| a | b))?;
            // A key that closed its window (⇧⌘W) was taken: the window has no state left to report.
            let Ok(state) = window.update(cx, |client, _, cx| {
                // A dispatched keystroke has no key-up: the next one is a new press, never a repeat.
                client.key_down = None;
                cx.notify();
                client.state_json()
            }) else {
                return Ok(("200 OK".to_owned(), serde_json::json!({"taken": taken, "closed": true})));
            };
            let mut body = state;
            body["taken"] = serde_json::Value::Bool(taken);
            Ok(("200 OK".to_owned(), body))
        }
        view::DebugAnswer::Eval(id, result) => {
            let timer = cx.background_executor().timer(EVAL_WAIT);
            Ok(match futures::future::select(result, timer).await {
                futures::future::Either::Left((Ok(Ok(text)), _)) => match serde_json::from_str::<serde_json::Value>(&text) {
                    Ok(value) => ("200 OK".to_owned(), serde_json::json!({"result": value})),
                    Err(e) => ("500 Internal Server Error".to_owned(), debug::error(&format!("the page's result was not JSON ({e}): {text}"))),
                },
                futures::future::Either::Left((Ok(Err(message)), _)) => ("422 Unprocessable Entity".to_owned(), debug::error(&message)),
                futures::future::Either::Left((Err(_), _)) => ("500 Internal Server Error".to_owned(), debug::error("the script's answer was dropped")),
                futures::future::Either::Right(_) => {
                    window.update(cx, |client, _, _| client.forget_snapshot_renders(&[id]))?;
                    ("504 Gateway Timeout".to_owned(), debug::error(&format!("the page did not answer within {} s", EVAL_WAIT.as_secs())))
                }
            })
        }
        view::DebugAnswer::Click(native, pane, (x, y), kind, clicks) => {
            let at = [f64::from(x), f64::from(y)];
            let down = native.call(serde_json::json!({"op": "post_mouse", "kind": kind.as_deref().unwrap_or("down"), "point": at, "clicks": clicks}));
            if kind.is_none() {
                native.call(serde_json::json!({"op": "post_mouse", "kind": "up", "point": at, "clicks": clicks}));
            }
            window.update(cx, |_, _, cx| cx.notify())?;
            Ok(("200 OK".to_owned(), serde_json::json!({"pane": pane, "x": x, "y": y, "target": down["target"]})))
        }
        view::DebugAnswer::Snapshot(target, settings) => {
            let mut any: gpui::AnyWindowHandle = window.into();
            if settings {
                match window.update(cx, |client, _, _| client.settings_handle()) {
                    Ok(Some(handle)) => any = handle,
                    _ => return Ok(("404 Not Found".to_owned(), debug::error("the Settings window is not open"))),
                }
            }
            let frame = any.update(cx, |_, window, cx| {
                wheel_views::terminal::draw_whole(window, cx);
                window.render_to_image()
            })?;
            let drawn: Result<(u32, u32, serde_json::Value)> = async {
                let mut frame = frame?;
                let panes = paste_native_panes(window, &mut frame, cx).await?;
                frame.save(&target)?;
                Ok((frame.width(), frame.height(), panes))
            }
            .await;
            match drawn {
                Ok((w, h, panes)) => {
                    let _ = window.update(cx, |client, _, _| client.log(format!("debug: window snapshot saved to {target}, {w}x{h}, native panes {panes}")));
                    Ok(("200 OK".to_owned(), serde_json::json!({"path": target, "width": w, "height": h, "native_panes": panes})))
                }
                Err(e) => Ok(("500 Internal Server Error".to_owned(), debug::error(&format!("the window could not be rendered to {target}: {e}")))),
            }
        }
    }
}

/// `POST /measure/sweep?seconds=2.5&by=300`: the window width swings `by` points either side of
/// where it starts, twice, for `seconds`, as the Swift app's `POST /windows?action=sweep`
/// does, one step due every 1/60 s. Each step resizes the window and draws one frame (`Window::draw`, the call the hidden
/// check uses, since a window never shown has no display link); the reply is the draw times.
async fn measure_sweep(window: view::ClientWindow, request: &debug::Request, cx: &mut gpui::AsyncApp) -> serde_json::Value {
    let num = |name: &str, default: f64| request.query.get(name).and_then(|v| v.parse::<f64>().ok()).unwrap_or(default);
    let (seconds, by) = (num("seconds", 2.5), num("by", 300.));
    let any: gpui::AnyWindowHandle = window.into();
    let Ok(start) = window.update(cx, |_, w, _| w.viewport_size()) else { return debug::error("no window") };
    // A person's drag holds the window's terminal resizes until the edge is let go (`live_resize`).
    let hold = |on: bool, cx: &mut gpui::AsyncApp| {
        let _ = window.update(cx, |client, _, cx| {
            appkit::live_resize::stand_in(on.then_some(true), cx);
            client.set_live_resize(on);
            cx.notify();
        });
    };
    hold(true, cx);
    let began = std::time::Instant::now();
    let (mut draws, mut gaps) = (vec![], vec![]);
    let mut last = began;
    loop {
        let t = began.elapsed().as_secs_f64();
        let width = if t < seconds { f64::from(f32::from(start.width)) + by * (t / seconds * 4. * std::f64::consts::PI).sin() } else { f64::from(f32::from(start.width)) };
        let ms = any.update(cx, |_, w, cx| {
            w.resize(gpui::size(gpui::px(width as f32), start.height));
            let drawn = std::time::Instant::now();
            w.draw(cx).clear();
            drawn.elapsed().as_secs_f64() * 1000.
        });
        let Ok(ms) = ms else { break };
        let now = std::time::Instant::now();
        gaps.push(now.duration_since(last).as_secs_f64() * 1000.);
        last = now;
        draws.push(ms);
        if t >= seconds {
            break;
        }
        // The next frame is due on a 60 Hz schedule from the start, so a slow frame is not
        // followed by a full interval of its own.
        let due = began + std::time::Duration::from_secs_f64((draws.len() as f64) / 60.);
        cx.background_executor().timer(due.saturating_duration_since(std::time::Instant::now())).await;
    }
    // A person lets go of the edge once the window shows its last size, so the hold ends only
    // after a frame drawn at the size AppKit applied (it can land after the draw that asked).
    for _ in 0..50 {
        if window.update(cx, |_, w, _| w.viewport_size() == start).unwrap_or(true) {
            break;
        }
        cx.background_executor().timer(std::time::Duration::from_millis(10)).await;
    }
    let _ = any.update(cx, |_, w, cx| w.draw(cx).clear());
    hold(false, cx);
    let stats = |v: &[f64]| {
        let mut s = v.to_vec();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let at = |p: f64| s.get(((s.len() as f64 - 1.) * p).round() as usize).copied().unwrap_or(0.);
        serde_json::json!({"median": at(0.5), "p95": at(0.95), "max": at(1.), "over_34": s.iter().filter(|m| **m > 34.).count()})
    };
    serde_json::json!({"frames": draws.len(), "wall_s": began.elapsed().as_secs_f64(), "draw_ms": stats(&draws), "frame_gap_ms": stats(&gaps)})
}

/// `POST /agent/typing?agent=&chars=300&per_second=10`: a person typing into `agent`'s composer,
/// one key every 1/`per_second` s through the window as a real key goes (`a`, a space every sixth),
/// until `chars` are typed. Answers at once, so a recording sees no request per key.
fn debug_typing(window: view::ClientWindow, request: &debug::Request, cx: &mut gpui::AsyncApp) -> (String, serde_json::Value) {
    let Some(agent) = request.query.get("agent").cloned() else { return ("400 Bad Request".to_owned(), debug::error("agent=<name> is required")) };
    let chars = request.query.get("chars").and_then(|v| v.parse::<usize>().ok()).unwrap_or(300);
    let per_second = request.query.get("per_second").and_then(|v| v.parse::<f64>().ok()).filter(|n| *n > 0.).unwrap_or(10.);
    match window.update(cx, |client, _, cx| {
        let focused = client.focus_agent(&agent);
        cx.notify();
        focused
    }) {
        Ok(true) => {}
        Ok(false) => return ("404 Not Found".to_owned(), debug::error("no agent pane shows that agent")),
        Err(_) => return ("404 Not Found".to_owned(), debug::error("the asking window is gone")),
    }
    let any: gpui::AnyWindowHandle = window.into();
    let interval = std::time::Duration::from_secs_f64(1. / per_second);
    cx.spawn(async move |cx| {
        for n in 0..chars {
            cx.background_executor().timer(interval).await;
            let (key, ch) = if n % 6 == 5 { ("space", " ") } else { ("a", "a") };
            let keystroke = gpui::Keystroke { modifiers: gpui::Modifiers::default(), key: key.to_owned(), key_char: Some(ch.to_owned()) };
            if any.update(cx, |_, w, cx| w.dispatch_keystroke(keystroke, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
    ("200 OK".to_owned(), serde_json::json!({}))
}

/// `POST /window/size?w=&h=`: the window's content takes that size in points, so a check
/// measures at a known size.
fn debug_window_size(window: view::ClientWindow, request: &debug::Request, cx: &mut gpui::AsyncApp) -> (String, serde_json::Value) {
    let num = |name: &str| request.query.get(name).and_then(|v| v.parse::<f32>().ok()).filter(|n| *n >= 100.);
    let (Some(w), Some(h)) = (num("w"), num("h")) else { return ("400 Bad Request".to_owned(), debug::error("w= and h= (at least 100) are required")) };
    let any: gpui::AnyWindowHandle = window.into();
    match any.update(cx, |_, win, _| win.resize(gpui::size(gpui::px(w), gpui::px(h)))) {
        Ok(()) => ("200 OK".to_owned(), serde_json::json!({"w": w, "h": h})),
        Err(_) => ("404 Not Found".to_owned(), debug::error("the asking window is gone")),
    }
}

/// `POST /servers/pair?name=` with the code `wheel remote pair` prints as the body: pairs with that
/// wheeld as `name` (default "Wheel app") on a background thread, since pairing waits on the network.
async fn debug_pair(request: &debug::Request, cx: &mut gpui::AsyncApp) -> (String, serde_json::Value) {
    let (code, name) = (request.body.clone(), request.query.get("name").cloned().unwrap_or_else(|| "Wheel app".to_owned()));
    let paired = cx.update(|cx| directory::pair(cx, code, name, None)).await;
    match paired {
        Ok(server) => ("200 OK".to_owned(), serde_json::json!({"id": server.id, "label": server.label, "addresses": server.addresses, "device": server.device()})),
        Err(e) => ("400 Bad Request".to_owned(), debug::error(&format!("{e:#}"))),
    }
}

/// `POST /servers/window?server=<id>`: a new main window on the paired wheeld `id`, opened as
/// `window` opens one; the reply names the new window.
fn debug_server_window(cx: &mut App, window: view::ClientWindow, request: &debug::Request) -> (String, serde_json::Value) {
    let Some(id) = request.query.get("server") else { return ("400 Bad Request".to_owned(), debug::error("server=<id> is required")) };
    let Some(server) = servers::load(&servers::default_file()).into_iter().find(|s| &s.id == id) else { return ("404 Not Found".to_owned(), debug::error("no paired server with that id")) };
    let endpoint = match servers::endpoint(&server, None) {
        Ok(e) => e,
        Err(e) => return ("500 Internal Server Error".to_owned(), debug::error(&format!("{e:#}"))),
    };
    let Ok((_, hidden)) = window.read(cx).map(|c| c.opener()) else { return ("404 Not Found".to_owned(), debug::error("the asking window is gone")) };
    match new_window(cx, endpoint, hidden, None, None, None).and_then(|w| Ok(w.read(cx)?.window_id().to_owned())) {
        Ok(id) => ("200 OK".to_owned(), serde_json::json!({"window": id, "server": server.id})),
        Err(e) => ("500 Internal Server Error".to_owned(), debug::error(&format!("{e:#}"))),
    }
}

/// Answer the debug server's requests until the server stops. A request that names no window goes
/// to `home` while it is open, else to the main window that was key last; a request whose window
/// is gone gets an error and the server keeps answering.
pub fn serve_debug(cx: &mut App, home: view::ClientWindow, mut server: debug::Server) {
    cx.spawn(async move |cx| {
        while let Some(request) = server.requests.next().await {
            let Some(window) = cx.update(|cx| if home.read(cx).is_ok() { Some(home) } else { view::focused_client(cx) }) else {
                request.respond(("404 Not Found".to_owned(), debug::error("no window is open")));
                continue;
            };
            // Measure mode (wheel-ynjo.19): a resize sweep that times every frame's draw.
            if request.method == "POST" && request.path == "/measure/sweep" {
                let report = measure_sweep(window, &request, cx).await;
                request.respond(("200 OK".to_owned(), report));
                continue;
            }
            if request.method == "POST" && matches!(request.path.as_str(), "/agent/typing" | "/window/size") {
                let answer = if request.path == "/agent/typing" { debug_typing(window, &request, cx) } else { debug_window_size(window, &request, cx) };
                request.respond(answer);
                continue;
            }
            if request.method == "POST" && request.path == "/servers/pair" {
                request.respond(debug_pair(&request, cx).await);
                continue;
            }
            if request.method == "POST" && request.path == "/servers/window" {
                request.respond(cx.update(|cx| debug_server_window(cx, window, &request)));
                continue;
            }
            match answer_debug(window, &request, cx).await {
                Ok(answer) => request.respond(answer),
                Err(_) if request.expired() => {}
                Err(e) => request.respond(("404 Not Found".to_owned(), debug::error(&format!("{e:#}")))),
            }
        }
    })
    .detach();
}

/// A window with a connection of its own, which a task feeds it until the window closes. Every
/// window is a separate client of wheeld (ADR-0022): its own socket, its own reported view.
pub fn open_window(
    cx: &mut App,
    endpoint: daemon::Endpoint,
    prefer_session: Option<String>,
    prefer_space: Option<String>,
    hidden: bool,
) -> Result<view::ClientWindow> {
    open_window_as(cx, endpoint, prefer_session, prefer_space, hidden, Opening::Main, new_window_place())
}

/// Where a new main window opens: where the last one closed, moved down and right by a title bar
/// while an open window already sits there, so the two never stack exactly.
fn new_window_place() -> Option<saved::Place> {
    windows::with(|r| {
        let mut place = saved::Place { fullscreen: false, ..r.closed.clone()? };
        while r.places.values().any(|p| p.display == place.display && p.frame[..2] == place.frame[..2]) {
            place.frame[0] += 28.;
            place.frame[1] += 28.;
        }
        Some(place)
    })
}

/// `open_window` for a main or a little window, at `place` when it is restored.
#[allow(clippy::too_many_arguments)]
pub fn open_window_as(
    cx: &mut App,
    endpoint: daemon::Endpoint,
    prefer_session: Option<String>,
    prefer_space: Option<String>,
    hidden: bool,
    opening: Opening,
    place: Option<saved::Place>,
) -> Result<view::ClientWindow> {
    // The window subscribes to its wheeld's one connection; when it closes it reports an empty
    // view and leaves (`Client::shutdown`), so wheeld forgets its view and what only it held.
    let (send, incoming) = connection(&endpoint).subscribe();
    let window = create_window(cx, send, endpoint, prefer_session, prefer_space, hidden, opening, place)?;
    pump(cx, window, window.shown(cx)?, incoming);
    Ok(window)
}

/// Feed `client` its subscription's events for as long as it lives, shown or not: a parked
/// client stays current, so showing it again asks wheeld for nothing.
/// The events from an `Up` through its `status` are delivered in one update, and a switch waiting
/// for this wheeld shows it after them, so no frame draws the window between two states.
fn pump(cx: &mut App, window: view::ClientWindow, client: gpui::Entity<view::Client>, mut incoming: daemon::Events) {
    let weak = client.downgrade();
    let task = cx.spawn(async move |cx| {
        let mut batch = daemon::UpBatch::default();
        while let Some(event) = incoming.next().await {
            let ready = batch.take(event);
            if ready.is_empty() {
                continue;
            }
            let delivered = cx.update(|cx| {
                let client = weak.upgrade().ok_or_else(|| anyhow::anyhow!("the window is gone"))?;
                ready.into_iter().try_for_each(|event| deliver_to(cx, window, &client, event).map(drop))?;
                let server = client.read(cx).server().to_owned();
                if window.read(cx)?.awaits(&server) {
                    window.show(cx, &server)?;
                    refresh_windows(cx);
                }
                anyhow::Ok(())
            });
            if delivered.is_err() {
                return;
            }
        }
    });
    // Each term's own stream reports on the client's channel; the window redraws after each event.
    let terms = client.update(cx, |client, _| client.terms.events.receiver.take());
    let weak = client.downgrade();
    let streams = terms.map(|mut events| {
        cx.spawn(async move |cx| {
            while let Some(first) = events.next().await {
                let mut batch = vec![first];
                // Output that queued while the window drew goes in one update.
                while let Ok(more) = events.try_recv() {
                    batch.push(more);
                }
                let delivered = cx.update(|cx| {
                    let client = weak.upgrade().ok_or_else(|| anyhow::anyhow!("the window is gone"))?;
                    term_events(cx, &client, batch);
                    anyhow::Ok(())
                });
                if delivered.is_err() {
                    return;
                }
            }
        })
    });
    client.update(cx, |client, _| client.set_pump(task, streams));
}

/// Show `session` of `endpoint`'s wheeld in `window`. A wheeld the window has shown before is
/// shown as it was left. A new one gets a client of its own, which the window moves to once that
/// wheeld's state arrives.
pub fn switch_server(cx: &mut App, window: view::ClientWindow, endpoint: daemon::Endpoint, session: String) {
    let server = endpoint.server().to_owned();
    if let Some(client) = window.loaded(cx, &server) {
        // One still waiting for its first answer is waited for again, never shown empty.
        let heard = client.read(cx).heard();
        client.update(cx, |client, _| client.prefer_session(&session));
        let shown = if heard {
            window.show(cx, &server).map(|()| refresh_windows(cx))
        } else {
            window.update(cx, |current, _, _| current.await_switch(&server))
        };
        if let Err(e) = shown {
            wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "switch to {server}: {e:#}");
        }
        return;
    }
    let Ok((window_id, hidden)) = window.read(cx).map(|c| (c.window_id().to_owned(), c.is_hidden())) else { return };
    let (send, incoming) = connection(&endpoint).subscribe();
    let client = new_client(cx, window_id, send, endpoint, Some(session), None, hidden, view::Client::start_parked);
    view::Client::observe_bodies(&client, cx);
    if hidden {
        appkit::keys::never_active();
    }
    let made = attach_host(cx, window, client.clone(), hidden)
        .and_then(|()| window.hold(cx, client.clone()))
        .and_then(|()| window.update(cx, |current, _, _| current.await_switch(&server)));
    match made {
        Ok(()) => pump(cx, window, client, incoming),
        Err(e) => wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "switch to {server}: {e:#}"),
    }
}

/// Hand `window` one thing the connection of the client it shows reported.
/// Hand `client` what its terms' streams reported; the window redraws once for the batch.
fn term_events(cx: &mut App, client: &gpui::Entity<view::Client>, batch: Vec<(String, u64, wheel_gpui_core::term_stream::StreamEvent)>) {
    client.update(cx, |client, cx| {
        for (term, stream, event) in batch {
            client.term_event(&term, stream, event);
        }
        if let Some(text) = client.terms.clipboard.take() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        // The window draws a frame for the new output; notifying the client would draw every agent body too.
        // A pane drawn alone wakes its drawing loop only through the client's notify.
        match client.term_feed.clone().filter(|_| !client.is_solo()) {
            Some(feed) => feed.update(cx, |_, cx| cx.notify()),
            None => cx.notify(),
        }
    });
}

/// Hand the window's client what its terms' streams have reported so far, for a caller that
/// delivers its connection's events itself ([`deliver`]) and so runs no [`pump`].
pub fn deliver_terms(cx: &mut App, window: view::ClientWindow) -> Result<usize> {
    let client = window.shown(cx)?;
    let batch: Vec<_> = client.update(cx, |client, _| {
        let mut batch = vec![];
        if let Some(events) = client.terms.events.receiver.as_mut() {
            while let Ok(event) = events.try_recv() {
                batch.push(event);
            }
        }
        batch
    });
    let count = batch.len();
    if count > 0 {
        term_events(cx, &client, batch);
    }
    Ok(count)
}

pub fn deliver(cx: &mut App, window: view::ClientWindow, event: daemon::Event) -> Result<bool> {
    let client = window.shown(cx)?;
    deliver_to(cx, window, &client, event)
}

/// Hand `client` of `window` one thing its connection reported. A window command acts on other
/// windows too, so it runs with the app rather than inside the window. Ok(true) for a layout; Err
/// when the window is gone, and then a window command it carried goes unanswered: there is no
/// connection left to answer on, and wheeld gives up on it after its wait.
fn deliver_to(cx: &mut App, window: view::ClientWindow, via: &gpui::Entity<view::Client>, event: daemon::Event) -> Result<bool> {
    // No window draws the pane wheeld wants a picture of: this one draws it alone, unseen.
    if let daemon::Event::DrawAlone { id, pane, full } = event {
        view::draw_alone(cx, via.clone(), id, pane, full);
        return Ok(false);
    }
    if let daemon::Event::Inspect { id, pane, action, arg } = event {
        view::inspect(cx, via.clone(), id, pane, action, arg);
        return Ok(false);
    }
    // A window nobody sees, drawing one pane, follows no request to show something.
    if let daemon::Event::Message(message) = &event
        && matches!(message.as_ref(), ServerMsg::SpaceFocused { .. })
        && via.read(cx).is_solo()
    {
        return Ok(false);
    }
    if let daemon::Event::Message(message) = &event
        && let ServerMsg::WindowRequest { id, command } = message.as_ref()
    {
        window.read(cx)?;
        answer_window_command(cx, window, via, *id, command.clone());
        return Ok(false);
    }
    // A parked client is not what its window shows: a focus request for it names no window.
    if let daemon::Event::Message(message) = &event
        && matches!(message.as_ref(), ServerMsg::SpaceFocused { .. })
        && via.read(cx).is_parked()
    {
        return Ok(false);
    }
    // Every window hears a focus request on its own connection; the one it names acts on it.
    if let daemon::Event::Message(message) = &event
        && let ServerMsg::SpaceFocused { space, pane } = message.as_ref()
    {
        let (id, sessions, server) = window.read(cx).map(|c| (c.window_id().to_owned(), c.layout_lists().0, c.server().to_owned()))?;
        // A space in a little window is shown there: that window focuses the pane and comes
        // front (AppModel.focus(space:) goes to the little window).
        if let Some(little) = windows::with(|r| r.little_showing(&server, space).map(|l| l.id.clone())) {
            if little == id {
                window.update(cx, |client, _, cx| {
                    cx.notify();
                    client.show_requested(space, pane.as_deref())
                })?;
                bring_front(cx, window);
            }
            return Ok(false);
        }
        // A space whose session no main window shows opens in a little window that belongs to
        // none (AppModel.showRequested), which focuses the pane once its layout lists it.
        let home = windows::session_holding(&sessions, space).map(|s| s.id.clone());
        let background = home.is_some_and(|home| windows::with(|r| !r.shows_session(&server, &home)));
        if windows::with(|r| view::focus_target(r, &server, &sessions, space)).as_deref() == Some(id.as_str()) && background {
            let opened = window.update(cx, |client, _, cx| {
                client.log(format!("space {space} focused by a request; it runs with no window, so it opens in a little window"));
                cx.notify();
                client.open_little(space, cx)
            })?;
            if let Some(handle) = opened.as_deref().and_then(window_handle) {
                let _ = handle.update(cx, |client, _, cx| {
                    cx.notify();
                    client.show_requested(space, pane.as_deref())
                });
            }
            return Ok(false);
        }
        if windows::with(|r| view::focus_target(r, &server, &sessions, space)).as_deref() == Some(id.as_str()) {
            let shown = window.update(cx, |client, _, cx| {
                cx.notify();
                client.show_requested(space, pane.as_deref())
            })?;
            if shown {
                bring_front(cx, window);
            }
        }
        return Ok(false);
    }
    window.read(cx)?;
    let (layout, plugins_due) = via.update(cx, |client, cx| {
        let layout = client.on_event(event);
        client.apply_interface_type(cx);
        if let Some(text) = client.terms.clipboard.take() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        cx.notify();
        (layout, client.take_plugins_due())
    });
    // A shot asked for now is drawn now, not on a frame macOS may never draw.
    if via.read(cx).has_pane_shots() {
        window.with_client(cx, via, |client, window, cx| client.start_pane_shots(window, cx))?;
    }
    if via.read(cx).has_feed_starts() {
        window.with_client(cx, via, |client, window, cx| client.run_pane_feeds(window, cx))?;
    }
    // A `plugin_ls` the throttle held back goes out when its window ends.
    if let Some(wait) = plugins_due {
        let client = via.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(wait).await;
            let _ = client.update(cx, |client, cx| {
                client.plugins_timer_fired();
                cx.notify();
            });
        })
        .detach();
    }
    Ok(layout)
}

/// Answer a window command wheeld forwarded to `via` (AppModel.answerWindowCommand): run it on
/// the app's windows and send what it came to back through `via`'s connection.
pub fn answer_window_command(cx: &mut App, window: view::ClientWindow, via: &gpui::Entity<view::Client>, id: u64, command: WindowCommand) {
    let result = run_window_command(cx, window, via, &command);
    via.update(cx, |client, cx| {
        client.window_answer(id, &command, result);
        cx.notify();
    });
}

fn run_window_command(cx: &mut App, window: view::ClientWindow, via: &gpui::Entity<view::Client>, command: &WindowCommand) -> Result<serde_json::Value, String> {
    let gone = |_| "the window wheeld asked has closed".to_owned();
    let (sessions, spaces) = via.read(cx).layout_lists();
    // The command came through one wheeld: it names that wheeld's windows, sessions and spaces.
    let server = via.read(cx).server().to_owned();
    window.read(cx).map_err(gone)?;
    let target = |text: &str| -> Result<(String, view::ClientWindow), String> {
        let id = windows::with(|r| windows::window_id(r, &server, text, &spaces))?;
        window_handle(&id).map(|h| (id.clone(), h)).ok_or_else(|| format!("window {id} has closed"))
    };
    match command {
        WindowCommand::Ls => Ok(windows::with(|r| windows::ls(r, &server, &sessions, &spaces))),
        WindowCommand::New { name, space } => {
            let held = space.as_deref().map(|s| windows::space_id(s, &spaces)).transpose()?;
            // The session holding the space, else the one the focused window shows.
            let session = held.as_deref().and_then(|space| windows::session_holding(&sessions, space)).map(|s| s.id.clone());
            let (endpoint, hidden) = via.read(cx).opener();
            let handle = new_window(cx, endpoint, hidden, session, held, name.clone()).map_err(|e| format!("{e:#}"))?;
            let new_id = handle.read(cx).map(|c| c.window_id().to_owned()).map_err(gone)?;
            Ok(serde_json::json!({"window": new_id}))
        }
        WindowCommand::Rename { window, name } => {
            let (id, handle) = target(window)?;
            let _ = handle.update(cx, |client, _, cx| {
                client.set_window_name(Some(name.clone()));
                cx.notify();
            });
            Ok(serde_json::json!({"window": id}))
        }
        WindowCommand::Close { window } => {
            let (id, handle) = target(window)?;
            // The window may be the one answering: it goes after its answer is queued, and its
            // connection writes every frame queued before the window's sender drops.
            if handle.update(cx, |client, _, _| client.log_close()).is_ok() {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                });
            }
            Ok(serde_json::json!({"window": id}))
        }
        WindowCommand::SpaceMove { space, to } => {
            let space = windows::space_id(space, &spaces)?;
            if to == "background" {
                return Err(windows::NO_BACKGROUND_MOVE.into());
            }
            let (id, handle) = target(to)?;
            let placed = handle.update(cx, |client, _, cx| {
                cx.notify();
                client.place(&space)
            });
            if placed.unwrap_or(false) {
                windows::with(|r| r.focused = Some(id.clone()));
                bring_front(cx, handle);
                Ok(serde_json::json!({"space": space, "to": id}))
            } else {
                Err(format!("window {id} shows no session to put {space} in"))
            }
        }
    }
}

/// At launch (AppModel.openLaunchWindows): open what `file` saved, per `saved::Saved::launch_plan`,
/// and keep writing the windows to it. `space` (`--space`) shows that space in the first window.
/// The handles in the order they opened; the focused window is the last main one.
pub fn launch(cx: &mut App, endpoint: daemon::Endpoint, space: Option<String>, hidden: bool, file: Option<std::path::PathBuf>) -> Result<Vec<view::ClientWindow>> {
    let saved = saved::Saved::load(file.as_ref());
    windows::with(|r| {
        r.closed = saved.closed.clone();
    });
    saved::start(cx, file, saved.restore, saved.badge_dock, saved.view_button);
    let opened = open_saved(cx, endpoint, space, hidden, &saved);
    if opened.is_err() {
        saved::stop();
    }
    opened
}

/// What launch does with a saved window, by its wheeld.
enum Reach {
    Open(Box<daemon::Endpoint>),
    Hold,
    Drop,
}

/// Open the windows `saved` says launch opens.
pub fn open_saved(cx: &mut App, endpoint: daemon::Endpoint, space: Option<String>, hidden: bool, saved: &saved::Saved) -> Result<Vec<view::ClientWindow>> {
    let plan = saved.launch_plan();
    wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "launch opens {} window(s), restore windows at launch {}", plan.len(), if saved.restore { "on" } else { "off" });
    // A window saved on a paired wheeld opens on it again. One whose wheeld is turned off or has
    // no readable credential, or when the list itself cannot be read, stays closed and stays in
    // the file; one whose wheeld is no longer paired stays closed and leaves it.
    let paired = servers::read(&servers::default_file());
    let on = |server: &Option<String>| -> Reach {
        let Some(id) = server else { return Reach::Open(Box::new(endpoint.clone())) };
        let paired = match &paired {
            Ok(paired) => paired,
            Err(e) => {
                wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "a saved window on {id} stays closed: {e:#}");
                return Reach::Hold;
            }
        };
        match paired.iter().find(|s| &s.id == id) {
            None => {
                wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "a saved window on {id} is dropped: that wheeld is not paired");
                Reach::Drop
            }
            Some(s) if !s.enabled => {
                wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "a saved window on {id} stays closed: that wheeld is turned off");
                Reach::Hold
            }
            Some(s) => match servers::endpoint(s, None) {
                Ok(endpoint) => Reach::Open(Box::new(endpoint)),
                Err(e) => {
                    wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "a saved window on {id} stays closed: {e:#}");
                    Reach::Hold
                }
            },
        }
    };
    // Held before any window opens, so no write in between drops them.
    let mut held = saved::Held::default();
    let mut opening = vec![];
    for launch in plan {
        let server = match &launch {
            saved::Launch::Main(w) => &w.server,
            saved::Launch::Little(l) => &l.server,
        };
        match (on(server), launch) {
            (Reach::Open(endpoint), launch) => opening.push((*endpoint, launch)),
            (Reach::Hold, saved::Launch::Main(w)) => held.windows.push(w),
            (Reach::Hold, saved::Launch::Little(l)) => held.littles.push(l),
            (Reach::Drop, _) => {}
        }
    }
    saved::hold(held);
    let mut handles = vec![];
    let mut space = space;
    for (endpoint, launch) in opening {
        let handle = match launch {
            saved::Launch::Main(w) => {
                // `--space` names a space of this Mac's wheeld.
                let shown = if w.server.is_none() { space.take().or(w.active) } else { w.active };
                let handle = open_window_as(cx, endpoint, w.session, shown, hidden, Opening::Main, w.place)?;
                let _ = handle.update(cx, |client, _, cx| {
                    client.set_sidebar(w.sidebar);
                    client.win.sidebar_width = crate::sidebar::width_at(w.sidebar_width.unwrap_or(crate::sidebar::WIDTH));
                    client.win.sidebar_collapsed = w.collapsed.into_iter().collect();
                    client.set_window_name(w.name);
                    client.set_pinned(w.pinned);
                    client.restore_view(w.mode, w.zoomed);
                    cx.notify();
                });
                handle
            }
            saved::Launch::Little(l) => {
                let handle = open_window_as(cx, endpoint, None, Some(l.space), hidden, Opening::Little, l.place)?;
                let _ = handle.update(cx, |client, _, cx| {
                    client.set_pinned(l.pinned);
                    client.restore_view(None, l.zoomed);
                    cx.notify();
                });
                handle
            }
        };
        handles.push(handle);
    }
    if let Some(last) = handles.iter().rev().find(|h| h.read(cx).is_ok_and(|c| !c.is_little())) {
        bring_front(cx, *last);
    }
    Ok(handles)
}

/// New Window, `wheel window new` and the Dock icon (AppModel.newWindow): a main window on
/// `session`, else the focused window's, showing `space` when one is named, with the focused
/// window's sidebar and `name`, brought front.
pub fn new_window(cx: &mut App, endpoint: daemon::Endpoint, hidden: bool, session: Option<String>, space: Option<String>, name: Option<String>) -> Result<view::ClientWindow> {
    // A session id is its wheeld's own: the focused window lends its session only on the same one.
    let (focused, sidebar) = windows::with(|r| (r.focused().filter(|w| w.server == endpoint.server()).and_then(|w| w.session.clone()), r.focused().map(|w| w.sidebar).unwrap_or(false)));
    let handle = open_window(cx, endpoint, session.or(focused), space, hidden)?;
    let _ = handle.update(cx, |client, _, cx| {
        client.set_sidebar(sidebar);
        client.set_window_name(name);
        cx.notify();
    });
    bring_front(cx, handle);
    Ok(handle)
}

/// The red light: the window closes at once, and a session no other window shows stays in the
/// background.
pub fn red_light(window: &mut gpui::Window, cx: &mut App) -> bool {
    if let Some(client) = view::ClientWindow::client_of(window, cx) {
        client.update(cx, |client, _| client.log_close());
    }
    true
}

/// Bring a window front and make it key, unless the app runs hidden for a check.
pub fn bring_front(cx: &mut App, handle: view::ClientWindow) {
    if handle.read(cx).is_ok_and(|c| !c.is_hidden()) {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
}
