//! Hidden regression check for the client, driven by tools/check.py against a fixture wheeld:
//! layout from the daemon, one native view per web and browser pane on its pane, terminal panes
//! drawn by GPUI with separate sessions, keyboard focus following a click, a divider drag with NSEvents the GPUI
//! view receives, the daemon keeping the ratio, following another client's change, and surviving
//! sessions and windows (header chips clicked with NSEvents, a second window with its own
//! connection and view, `wheel client ls` reporting each), an agent pane whose reply's Markdown
//! is drawn as blocks (a fenced block with its language and syntax colours) and selected with the
//! pointer and copied with Command-C, and surviving
//! a browser pane sent to a file page by `wheel pane page`, serving `wheel pane console`, `eval`,
//! `dom`, `shot` and `record`, its address field typed into and its back button pressed with
//! wheeld's layout following, a failed load shown and cleared, and surviving
//! an older wheeld (the fixture daemon behind a proxy that lowers the protocol number in its
//! `status`): a second window shows only "The server was updated." with Restart Server, whose
//! click runs the stop and start commands, and surviving
//! a wheeld restart: the link reads down, comes back up on its own, and every native view is
//! opened again on the new daemon.
//! The window is never visible, key or active.
use anyhow::{Context as _, Result, ensure};
use gpui::AsyncApp;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use wheel_proto::{ClientMsg, ServerMsg};
use wheel_gpui::{browser::CHROME, daemon::*, header::{Chip, Hit}, layout::Rect, native::Native, transcript::{Kind, ToolRow}, view::{Client, ClientWindow, Drawn, HostActions as _, Link, PLUGIN_COMPONENTS, TITLE}};

/// A connection and the check's one subscriber of it, which the check pumps by hand into the
/// window it opened over `send`.
struct Connection {
    send: Outbox,
    incoming: Events,
    _held: wheel_gpui::daemon::Connection,
}
impl Connection {
    /// A subscriber of the app's own connection to `endpoint`'s wheeld, which the windows the app
    /// opens share: wheeld sees one Mac app, as it does with the real one.
    fn shared(endpoint: &Endpoint) -> Self {
        let held = wheel_gpui::connection(endpoint);
        let (send, incoming) = held.subscribe();
        Self { send, incoming, _held: held }
    }
    /// A connection of its own, for a stand-in wheeld the app's windows do not share.
    fn open(endpoint: Endpoint) -> Self {
        let held = wheel_gpui::daemon::Connection::open(endpoint);
        let (send, incoming) = held.subscribe();
        Self { send, incoming, _held: held }
    }
}

/// The holes cut in a pane's native view for what is drawn over it: every hole but the thin
/// strips and corner rows that let the pane's own border show.
fn covers(pane: &Value) -> Vec<Value> {
    pane["bridge"]["holes"].as_array().into_iter().flatten().filter(|h| h[2].as_f64().is_some_and(|w| w > 2.) && h[3].as_f64().is_some_and(|h| h > 2.) ).cloned().collect()
}

/// Nothing is cut out of a pane's native view but its border.
fn uncovered(pane: &Value) -> bool {
    let Some(holes) = pane["bridge"]["holes"].as_array() else { return false };
    // Two side strips and one bottom strip, `at` being a hole's width or height.
    let strips = |at: usize| holes.iter().filter(|h| h[at] == 1.0 && h[5 - at].as_f64().is_some_and(|long| long > 2.)).count();
    strips(2) == 2 && strips(3) == 1 && covers(pane).is_empty()
}

/// The CPU time this thread has used, in milliseconds.
fn thread_cpu_ms() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes only the timespec it is handed.
    let failed = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    assert_eq!(failed, 0, "clock_gettime(CLOCK_THREAD_CPUTIME_ID) failed");
    t.tv_sec as f64 * 1000. + t.tv_nsec as f64 / 1e6
}
async fn tick(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}
/// A web pane is ready when its page loaded.
fn web_ready(s: &Value, pane: &str) -> bool {
    s["panes"][pane]["loads"].as_array().is_some_and(|a| !a.is_empty())
}

async fn wait(native: &Native, what: &str, pred: impl Fn(&Value) -> bool, cx: &mut AsyncApp) -> Result<Value> {
    for _ in 0..200 {
        let s = native.status();
        if pred(&s) {
            return Ok(s);
        }
        tick(cx, 100).await;
    }
    anyhow::bail!("timed out waiting for {what}: {}", native.status())
}
fn draw(window: ClientWindow, path: Option<PathBuf>, cx: &mut AsyncApp) -> Result<()> {
    draw_handle(window.into(), path, cx)
}

fn draw_handle(window: gpui::AnyWindowHandle, path: Option<PathBuf>, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |_, window, cx| {
        window.draw(cx).clear();
        if let Some(path) = path {
            window.render_to_image()?.save(path)?;
        }
        anyhow::Ok(())
    })??;
    Ok(())
}
fn settings_handle(window: ClientWindow, cx: &mut AsyncApp) -> Result<gpui::AnyWindowHandle> {
    draw(window, None, cx)?;
    window.update(cx, |c, _, _| c.settings_handle())?.context("Settings has no window")
}

fn draw_settings(window: ClientWindow, path: Option<PathBuf>, cx: &mut AsyncApp) -> Result<()> {
    draw_handle(settings_handle(window, cx)?, path, cx)
}

/// Each key through the window's own dispatch, as a typed key arrives: a frame first, so an open
/// field's input holds the keyboard and takes the keys that edit text.
fn press(window: ClientWindow, keys: &[gpui::Keystroke], cx: &mut AsyncApp) -> Result<()> {
    press_handle(window.into(), keys, cx)
}

fn press_handle(window: gpui::AnyWindowHandle, keys: &[gpui::Keystroke], cx: &mut AsyncApp) -> Result<()> {
    for k in keys {
        draw_handle(window, None, cx)?;
        window.update(cx, |_, window, cx| window.dispatch_keystroke(k.clone(), cx))?;
    }
    if cx.update(|cx| cx.windows().contains(&window)) {
        draw_handle(window, None, cx)?;
    }
    Ok(())
}
/// The keystroke a chord such as `cmd-v`, `a` or `shift-d` names, with the character a plain or
/// shifted letter types.
fn chord(s: &str) -> gpui::Keystroke {
    let mut k = gpui::Keystroke::parse(s).unwrap();
    let m = &k.modifiers;
    if k.key.chars().count() == 1 && !(m.platform || m.control || m.alt) {
        k.key_char = Some(if m.shift { k.key.to_uppercase() } else { k.key.clone() });
    }
    k
}
/// Every native pane's own pixels: WKWebView snapshots.
async fn shot(native: &Native, directory: &std::path::Path, cx: &mut AsyncApp) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    native.call(json!({"op":"snapshot","directory":directory}));
    if wait(native, "WK snapshots", |s| s["snapshots_pending"] == 0, cx).await.is_ok() {
        return Ok(());
    }
    let s = native.status();
    let waiting: Vec<Value> = s["snapshots_waiting"].as_array().cloned().unwrap_or_default().iter()
        .map(|id| { let p = &s["panes"][id.as_str().unwrap_or("")]; json!({"pane": id, "kind": p["kind"], "url": p["url"], "loads": p["loads"], "hidden": p["hidden"]}) }).collect();
    anyhow::bail!("WK snapshots unanswered after 20 s: {waiting:?}; native errors {}", s["errors"])
}
fn identity(status: &Value, pane: &str) -> String {
    status["panes"][pane]["view_identity"].as_str().unwrap_or_default().to_owned()
}
fn frame(status: &Value, pane: &str) -> [f64; 4] {
    let f = &status["panes"][pane]["frame_top"];
    [0, 1, 2, 3].map(|i| f[i].as_f64().unwrap_or(-1.))
}
/// Whether frame `a` is pane `r`'s body: under the title, and for a browser pane under its chrome too.
fn on_body(a: [f64; 4], r: Rect, kind: &str) -> bool {
    let top = if kind == "browser" { TITLE + CHROME } else { TITLE };
    (a[0] - f64::from(r.x)).abs() < 1.0 && (a[1] - f64::from(r.y + top)).abs() < 1.0 && (a[2] - f64::from(r.w)).abs() < 1.0 && (a[3] - f64::from(r.h - top)).abs() < 1.0
}
/// A body GPUI lays out inside pane `r`: under the title row, within the pane's 1 pt border on every edge.
fn drawn_on_body(a: [f64; 4], r: Rect) -> bool {
    let (x, y, w, h) = (f64::from(r.x), f64::from(r.y + TITLE), f64::from(r.w), f64::from(r.h - TITLE));
    let near = |v: f64, want: f64| (v - want).abs() <= 2.0;
    near(a[0], x) && near(a[1], y) && near(a[0] + a[2], x + w) && near(a[1] + a[3], y + h)
}
/// A point in empty pane `r`'s body left of the pane picker's column, where a press lands on the pane itself.
fn empty_body_point(r: Rect) -> [f64; 2] {
    [f64::from(r.x + 5.), f64::from(r.y + r.h / 2.)]
}
/// The text terminal pane `pane` shows, from the client's state (`panes[<id>].terminal`).
fn viewport(state: &Value, pane: &str) -> String {
    state["panes"][pane]["terminal"]["viewport"].as_str().unwrap_or_default().to_owned()
}
/// The grid terminal pane `pane` last drew at, `[cols, rows]`.
fn last_grid(state: &Value, pane: &str) -> Value {
    state["panes"][pane]["terminal"]["grids"].as_array().and_then(|a| a.last()).cloned().unwrap_or(Value::Null)
}
/// Every grid sent to wheeld for the term pane `pane` shows, oldest first.
fn sent_grids(state: &Value, pane: &str) -> Vec<Value> {
    state["panes"][pane]["terminal"]["sent_grids"].as_array().cloned().unwrap_or_default()
}
/// The client's state, as `GET /state` answers it.
fn client_state(window: ClientWindow, cx: &mut AsyncApp) -> Result<Value> {
    Ok(window.update(cx, |c, _, _| c.state_json())?)
}
/// Waits until `pred` holds of the client's state, pumping the connection and drawing between
/// reads: a terminal's output reaches the window only through the connection, and its grid and
/// focus are what its last frame drew.
async fn until_state(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, what: &str, pred: impl Fn(&Value) -> bool, cx: &mut AsyncApp) -> Result<Value> {
    for _ in 0..200 {
        pump(connection, 100, layouts, window, cx).await?;
        draw(window, None, cx)?;
        let s = client_state(window, cx)?;
        if pred(&s) {
            return Ok(s);
        }
    }
    anyhow::bail!("timed out waiting for {what}: {}", client_state(window, cx)?["panes"])
}
/// One POST to a debug route, run the way the debug server runs it (`answer_debug`); its body
/// when it answers 200.
async fn route(window: ClientWindow, path: &str, query: &[(&str, &str)], body: &str, cx: &mut AsyncApp) -> Result<Value> {
    let (reply, _) = std::sync::mpsc::channel();
    let request = wheel_gpui::debug::Request {
        method: "POST".into(), path: path.into(), query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        body: body.into(), deadline: std::time::Instant::now() + Duration::from_secs(60), reply,
    };
    let (status, answer) = wheel_gpui::answer_debug(window, &request, cx).await?;
    ensure!(status == "200 OK", "POST {path} {query:?} answered {status}: {answer}");
    Ok(answer)
}
/// Terminal pane `pane` as GPUI draws it: the window drawn, cut to the pane's frame and saved to
/// `path`. Returns the colour of the body's bottom-right corner, inset past any text, which is the
/// terminal's background.
fn terminal_picture(window: ClientWindow, pane: &str, path: &std::path::Path, cx: &mut AsyncApp) -> Result<[u8; 3]> {
    let s = client_state(window, cx)?;
    let four = |v: &Value| -> [f32; 4] { [0, 1, 2, 3].map(|i| v[i].as_f64().unwrap_or(0.) as f32) };
    let (frame, body) = (four(&s["panes"][pane]["frame"]), four(&s["panes"][pane]["terminal"]["body"]));
    ensure!(frame[2] > 0. && body[2] > 0., "terminal {pane} has no frame {} or body {}", s["panes"][pane]["frame"], s["panes"][pane]["terminal"]["body"]);
    let any: gpui::AnyWindowHandle = window.into();
    Ok(any.update(cx, |_, w, cx| -> Result<[u8; 3]> {
        w.draw(cx).clear();
        let image = w.render_to_image()?;
        let scale = image.width() as f32 / f32::from(w.viewport_size().width);
        let [x, y] = [frame[0], frame[1]].map(|v| ((v * scale) as u32).min(image.width().saturating_sub(1)));
        let (cw, ch) = (((frame[2] * scale) as u32).min(image.width() - x), ((frame[3] * scale) as u32).min(image.height() - y));
        image::imageops::crop_imm(&image, x, y, cw, ch).to_image().save(path)?;
        let [px, py] = [body[0] + body[2] - 6., body[1] + body[3] - 6.].map(|v| (v * scale) as u32);
        let p = image.get_pixel(px.min(image.width() - 1), py.min(image.height() - 1));
        Ok([p[0], p[1], p[2]])
    })??)
}

/// What `wheel client ls --json` says each GPUI window shows: (window id, session, space, pane).
fn reported_views() -> Result<Vec<(String, Option<String>, Option<String>, Option<String>)>> {
    let cli = std::env::var("WHEEL_CLIENT_CLI")?;
    let out = std::process::Command::new(&cli)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "client", "ls", "--json"])
        .output()?;
    let clients: Vec<wheel_proto::ClientInfo> = serde_json::from_slice(&out.stdout)?;
    Ok(clients.into_iter().flat_map(|c| c.windows).filter(|w| w.window.starts_with("gpui-"))
        .map(|w| (w.window, w.session, w.space, w.pane)).collect())
}
async fn reported(window: &str, what: &str, want: impl Fn(&(String, Option<String>, Option<String>, Option<String>)) -> bool, cx: &mut AsyncApp) -> Result<()> {
    for _ in 0..60 {
        if reported_views()?.iter().any(|w| w.0 == window && want(w)) {
            return Ok(());
        }
        tick(cx, 100).await;
    }
    anyhow::bail!("wheeld never reported {what} for {window}: {:?}", reported_views()?)
}
/// Click a header chip with a real NSEvent pair on the window's own views, then draw.
async fn click_chip(window: ClientWindow, hit: Hit, cx: &mut AsyncApp) -> Result<()> {
    let (native, chip): (_, Option<Chip>) = window.update(cx, |c, _, _| (c.native(), c.header_chips().into_iter().find(|chip| chip.hit == hit)))?;
    let chip = chip.ok_or_else(|| anyhow::anyhow!("no header chip {hit:?}"))?;
    let at = [f64::from(chip.rect.x + chip.rect.w / 2.), f64::from(chip.rect.y + chip.rect.h / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":at}));
    for _ in 0..3 {
        tick(cx, 100).await;
        draw(window, None, cx)?;
    }
    Ok(())
}
/// Switch the window to `mode`: the mode menu is gone from the Spaces and Agents rows, so the
/// client's own entry point (the one ⌥⌘1-3 run) takes it there.
async fn pick_mode(window: ClientWindow, mode: &str, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |c, _, _| c.set_mode(mode))?;
    for _ in 0..3 {
        tick(cx, 100).await;
        draw(window, None, cx)?;
    }
    Ok(())
}
/// Switch the window to `session` the way a person does: a real click on the title row's host
/// button, then one on the session's row in the switcher.
async fn switch_session(window: ClientWindow, session: &str, cx: &mut AsyncApp) -> Result<()> {
    click_chip(window, Hit::Host, cx).await?;
    let (native, row) = window.update(cx, |c, _, _| (c.native(), c.switcher_placed().and_then(|(rows, placed)| rows.into_iter().zip(placed.rows).find(|(r, _)| r.id == format!("session:{}:{session}", c.server())).map(|(_, r)| r))))?;
    let row = row.ok_or_else(|| anyhow::anyhow!("the switcher lists no {session}"))?;
    let at = [f64::from(row.x + row.w / 2.), f64::from(row.y + row.h / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":at}));
    for _ in 0..3 {
        tick(cx, 100).await;
        draw(window, None, cx)?;
    }
    ensure!(window.update(cx, |c, _, _| c.title_menu.is_none())?, "the session menu stayed open after the row was clicked");
    Ok(())
}
fn shown(window: ClientWindow, cx: &mut AsyncApp) -> Result<(Option<String>, Option<String>)> {
    Ok(window.update(cx, |c, _, _| (c.session_id().map(str::to_owned), c.space_id().map(str::to_owned)))?)
}

/// Run `wheel` with `args` while the connection is pumped: a `pane page`, `shot` or `eval` waits on
/// wheeld, which waits on this client's answer, so the frames must flow while the command runs.
async fn run_pumped(args: &[&str], connection: &mut Connection, layouts: &mut usize, window: ClientWindow, cx: &mut AsyncApp) -> Result<(bool, String, String)> {
    let cli = std::env::var("WHEEL_CLIENT_CLI")?;
    let mut child = std::process::Command::new(&cli)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args)
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn()?;
    let mut done = None;
    for _ in 0..600 {
        pump(connection, 100, layouts, window, cx).await?;
        if let Some(status) = child.try_wait()? {
            done = Some(status);
            break;
        }
    }
    if done.is_none() {
        child.kill()?;
    }
    let out = child.wait_with_output()?;
    Ok((done.is_some_and(|s| s.success()), String::from_utf8_lossy(&out.stdout).trim().to_owned(), String::from_utf8_lossy(&out.stderr).trim().to_owned()))
}

/// Waits until the Claude Code stand-in runs in the terminal `pane` shows, which it prints as
/// `claude-fake <session> ready`: wheeld samples the terminal for a running agent when asked to
/// show it as a chat, and refuses until it finds one. The conversation the pane remembers is no
/// signal, since the switch to the terminal sets it before the resume command starts.
async fn until_stand_in_ready(pane: &str, connection: &mut Connection, layouts: &mut usize, window: ClientWindow, cx: &mut AsyncApp) -> Result<()> {
    let (ok, out, err) = run_pumped(&["term", "read", pane, "--until", " ready", "--timeout", "40"], connection, layouts, window, cx).await?;
    ensure!(ok, "the Claude Code stand-in never started in {pane}'s terminal: {err} {}", out.lines().rev().take(5).collect::<Vec<_>>().join(" | "));
    Ok(())
}

/// One request to the client's debug server from a thread, answered while this check keeps
/// pumping the connection and handing the server's requests to the window, as `serve_debug` does
/// in the real binary. Returns the status code and the JSON body.
async fn http(debug: &mut wheel_gpui::debug::Server, method: &str, target: &str, headers: &[(&str, &str)], connection: &mut Connection, layouts: &mut usize, window: ClientWindow, cx: &mut AsyncApp) -> Result<(u16, Value)> {
    use std::io::{Read as _, Write as _};
    let port = debug.port;
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\n");
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    let request = format!("{head}\r\n");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<Vec<u8>> {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))?;
            stream.write_all(request.as_bytes())?;
            let mut out = Vec::new();
            stream.read_to_end(&mut out)?;
            Ok(out)
        })();
        let _ = tx.send(result);
    });
    let raw = loop {
        pump(connection, 50, layouts, window, cx).await?;
        while let Ok(req) = debug.requests.try_recv() {
            req.respond(wheel_gpui::answer_debug(window, &req, cx).await?);
        }
        if let Ok(result) = rx.try_recv() {
            break result?;
        }
    };
    let text = String::from_utf8_lossy(&raw).into_owned();
    let code: u16 = text.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| anyhow::anyhow!("no status line in {text:?}"))?;
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    Ok((code, serde_json::from_str(body).unwrap_or(Value::String(body.to_owned()))))
}

async fn pump(connection: &mut Connection, ms: u64, layouts: &mut usize, window: ClientWindow, cx: &mut AsyncApp) -> Result<()> {
    let end = std::time::Instant::now() + Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        while let Ok(event) = connection.incoming.try_recv() {
            if cx.update(|app| wheel_gpui::deliver(app, window, event))? {
                *layouts += 1;
            }
        }
        cx.update(|app| wheel_gpui::deliver_terms(app, window))?;
        tick(cx, 50).await;
    }
    Ok(())
}

/// What every step of the check shares: the pane host, the first window's connection and views, the
/// count of layouts it received, the fixture's terminal markers and the output folder.
struct Run {
    connection: Connection,
    layouts: usize,
    window: ClientWindow,
    native: std::rc::Rc<Native>,
    markers: Value,
    output: PathBuf,
}

/// Each terminal whose grid changed since `before_status` sent exactly one grid, the one it drew
/// last; the others sent nothing. Both states are the client's.
fn settled_once(after: &Value, terms: &[&String], before: &[Vec<Value>], before_status: &Value, what: &str) -> Result<Value> {
    let mut resized = 0;
    let mut per = serde_json::Map::new();
    for (i, t) in terms.iter().enumerate() {
        let sent = sent_grids(after, t);
        let new = &sent[before[i].len().min(sent.len())..];
        let now = last_grid(after, t);
        if now != last_grid(before_status, t) {
            ensure!(new.len() == 1 && new[0] == now, "{what}: terminal {t} sent {new:?} after the move, wanted only its last grid {now}");
            resized += 1;
        } else {
            ensure!(new.is_empty(), "{what}: terminal {t} kept its grid {now} and still sent {new:?}");
        }
        per.insert(t.to_string(), json!({"sent_new": new, "last_grid": now}));
    }
    ensure!(resized > 0, "{what}: no terminal changed size: {per:?}");
    Ok(Value::Object(per))
}
async fn type_line(native: &Native, text: &str, cx: &mut AsyncApp) {
    for ch in text.chars() {
        native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch)}));
        tick(cx, 15).await;
    }
    native.call(json!({"op":"post_key","text":"\r","code":36}));
}
async fn erase(native: &Native, count: usize, cx: &mut AsyncApp) {
    for _ in 0..count {
        native.call(json!({"op":"post_key","text":"\u{7f}","code":51}));
        tick(cx, 10).await;
    }
    tick(cx, 100).await;
}
async fn type_text(native: &Native, text: &str, cx: &mut AsyncApp) {
    for ch in text.chars() {
        native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch)}));
        tick(cx, 15).await;
    }
    tick(cx, 150).await;
}

/// Runs each step in order. A step takes the shared `Run` and what it reads from earlier steps, and
/// hands back the `Run` and what later steps and the report read.
async fn experiment(output: PathBuf, cx: &mut AsyncApp) -> Result<Value> {
    let (run, first, native_panes, terminals, loaded, before, before_state, rects, aligned, own, click, focused, typed, leaked, terminal_report, saved_file) = layout_and_terminals(output, cx).await?;
    let webs: Vec<&String> = native_panes.iter().filter(|p| p.1 == "web").map(|p| &p.0).collect();
    let terms: Vec<&String> = terminals.iter().collect();
    let target = terms[1];
    let (run, split, parent, start, moved, drag_steps, drag_settled, window_resize, after_drag, after_status, saved, status, external, external_status, cli) = focus_and_resizes(run, terms.clone(), target, cx).await?;
    let (run, agent_pane, agent_name, agent_rect, cli_path, agent_report) = agent_turns(run, rects.clone(), cx).await?;
    let (run, chat_lines_report) = chat_lines(run, agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, dictation_report) = dictation(run, agent_name.clone(), cx).await?;
    let (run, voice_report) = voice_mode(run, agent_pane.clone(), agent_name.clone(), cx).await?;
    let (run, speech_settings_report) = speech_settings(run, cx).await?;
    eprintln!("check: settings.speech {speech_settings_report}");
    // In the log too, since a later step's failure leaves no report.json.
    eprintln!("check: composer.dictation {dictation_report}\ncheck: composer.voice {voice_report}");
    let (run, markdown_report) = markdown_reply(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, image_report) = inline_image(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, mermaid_report) = mermaid_reply(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, chart_report) = chart_reply(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, cards_report) = transcript_cards(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), terms[0].clone(), cx).await?;
    let (run, footer_report) = footer(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, links_report) = chat_links(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), terms[0].clone(), cx).await?;
    let (run, buttons_inside_short_pane, resolved_from_cli, status_report) = statuses(run, agent_pane.clone(), agent_name.clone(), agent_rect.clone(), cli_path.clone(), cx).await?;
    let (run, splits_above, perm_card, card_shown, answered_by_key, question_card, question_options, clicked, question_answer) = perm_cards(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, racks_keys_report) = racks_keys(run, agent_pane.clone(), agent_name.clone(), cx).await?;
    eprintln!("check: perms.racks_keys {racks_keys_report}");
    let (run, commands_listed, by_arrows, co_listed, by_tab, by_click, queue_ids, took_back, cleared_queue, queued_then_sent, saw_sending, control_return_ran, esc_stopped) = composer_and_queue(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, attachments_report) = attachments(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, conversations_from, listed, old_id, new_id, new_id_differs, recent_report, resumed_rows, codex_pane_streams, elsewhere_report) = conversations(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, paging_report) = conversation_paging(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), old_id.clone(), cx).await?;
    eprintln!("check: conversations.paging {paging_report}");
    let (run, fork_row, fork_text, fork_rows, reply_buttons, fork_report) = fork_and_reply_buttons(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), cx).await?;
    let (run, message_menu_report, scroll_report) = message_menu_and_scroll(run, agent_pane.clone(), agent_name.clone(), cli_path.clone(), old_id.clone(), splits_above.clone(), click.clone(), fork_row.clone(), fork_text.clone(), cx).await?;
    let (run, running_report) = running_strip(run, agent_pane.clone(), agent_name.clone(), cx).await?;
    let (run, running_full_report) = running_full_view(run, agent_pane.clone(), agent_name.clone(), cx).await?;
    let (run, running_workflow_report) = running_workflow(run, agent_pane.clone(), agent_name.clone(), cx).await?;
    let (run, steps_report) = step_list(run, agent_pane.clone(), agent_name.clone(), cx).await?;
    let (run, plus_menu_report) = plus_menu(run, agent_name.clone(), cx)?;
    let conversations_report = json!({"plus_menu": plus_menu_report, "reply_buttons": reply_buttons, "recent": recent_report, "open_elsewhere": elsewhere_report, "listed": listed, "new_id_differs": new_id_differs, "resumed_rows": resumed_rows, "codex_pane_streams": codex_pane_streams, "old_id": old_id, "new_id": new_id, "opened_from": conversations_from, "paging": paging_report});
    let composer_report = json!({"commands_listed": commands_listed, "picked_by_arrows": by_arrows, "co_listed": co_listed, "picked_by_tab": by_tab, "picked_by_click": by_click,
        "queued_then_sent": queued_then_sent, "saw_sending_now": saw_sending, "cleared_queue": cleared_queue, "took_back": took_back, "control_return_ran": control_return_ran, "esc_stopped_with_draft": esc_stopped, "queue_actions": queue_ids});
    let perms_report = json!({"card_shown": card_shown, "answered_by_key": answered_by_key, "resolved_from_cli": resolved_from_cli,
        "racks_keys": racks_keys_report, "question_options": question_options, "buttons_inside_short_pane": buttons_inside_short_pane, "question_answer": question_answer, "questions_clicked": clicked.len(), "card": perm_card, "question_card": question_card});
    let (run, first_session_id, sidebar_report) = sidebar(run, click.clone(), cx).await?;
    let (run, title_report) = title_and_bottom_rows(run, first_session_id.clone(), native_panes.clone(), cx).await?;
    let (run, mirrors_report) = mirrors(run, terms[0].clone(), agent_pane.clone(), cli_path.clone(), cx).await?;
    let (run, restore, first_session, first_space, both, distinct, hidden_native, second, second_session, native2, id1, id2, f1, f2, dragged, drag_dir, from2, over_window, window2_sees, after_window, desk, little_id, little_owner, little_frame, over_desk_floats, aim, chip_expect, chip_over_window) = second_window_and_space_drags(run, saved_file.clone(), native_panes.clone(), webs.clone(), cx).await?;
    let (run, card, card_hint, over_card) = space_drag_to_popover(run, dragged.clone(), f2.clone(), first_session.clone(), from2.clone(), native2.clone(), second.clone(), cx).await?;
    let (run, pane_away) = pane_drag_out_of_window(run, f1.clone(), f2.clone(), id1.clone(), id2.clone(), second.clone(), native2.clone(), second_session.clone(), first_space.clone(), dragged.clone(), drag_dir.clone(), native_panes.clone(), cx).await?;
    let space_drags = json!({
        "window_frames": [f1, f2],
        "onto_window": {"target": over_window["target"], "hint": over_window["hint"], "window2_insertion": window2_sees["insertion"], "window2_chip": window2_sees["chip"], "session_after": after_window.0},
        "onto_desktop": {"drop": [desk.0, desk.1], "little": little_id, "owner": little_owner, "frame": little_frame},
        "onto_card": {"target": over_card["target"], "hint": card_hint, "card": [card.frame.x, card.frame.y, card.frame.w, card.frame.h]},
        "chip": {"aim": [aim.0, aim.1], "frame": chip_over_window["frame"], "expected_origin": [chip_expect.0, chip_expect.1]},
        "card": {"drop": [desk.0, desk.1], "frame": over_desk_floats["card"]["frame"], "chip_shown": over_desk_floats["chip"]["shown"]},
        "pane_away": pane_away,
    });
    let sessions_windows = json!({"restore": restore, "space_drags": space_drags, "first_session": first_session, "second_session": second_session, "views_with_two_windows": both.iter().map(|w| json!([w.0, w.1, w.2, w.3])).collect::<Vec<_>>(),
        "second_session_hides_first_space_views": hidden_native["panes"].as_object().map(|p| p.len()), "views_distinct_between_windows": distinct});
    let (run, windows_report) = window_commands(run, first_session.clone(), id1.clone(), cx).await?;
    let (run, little_report) = little_windows(run, id1.clone(), cx).await?;
    let (run, plugin_panes_report) = plugin_panes(run, first_session.clone(), first_space.clone(), native_panes.clone(), cx).await?;
    let (run, web_report) = web_panes(run, webs.clone(), cli_path.clone(), before.clone(), cx).await?;
    let (run, browser_report) = browser_pane(run, native_panes.clone(), cx).await?;
    let (run, commands_report) = command_palette(run, cli_path.clone(), terms.clone(), cx).await?;
    let (run, settings_report) = settings_window(run, cli_path.clone(), cx).await?;
    let (run, fields_report) = text_fields(run, native_panes.clone(), agent_pane.clone(), cx).await?;
    let (run, notices_report) = notices(run, native_panes.clone(), cx).await?;
    let (run, debug, bearer, unauthorized, origin_refused, missing, state_keys, sleep_row, lists_seen, card_rows, snapshot_bytes, stopped, front_refused, fixture_space) = debug_server_and_processes(run, terms.clone(), cx).await?;
    let (run, debug, grid, grid_a, grid_b, grid_c, a, c, menu_ids, docked, area, popped_card_report) = pane_grid(run, first_session_id.clone(), debug, bearer.clone(), cx).await?;
    let (run, debug, card_drops_report, tray_report) = card_drops_and_tray(run, debug, bearer.clone(), grid.clone(), grid_a.clone(), grid_b.clone(), grid_c.clone(), area.clone(), cx).await?;
    let (run, debug, zoom_report) = zoom(run, debug, bearer.clone(), grid.clone(), grid_a.clone(), grid_b.clone(), grid_c.clone(), cli.clone(), cx).await?;
    let (run, debug, header_report, new_space) = pane_header(run, debug, bearer.clone(), grid.clone(), grid_a.clone(), grid_b.clone(), cli.clone(), fixture_space.clone(), cx).await?;
    let frame = |s: &Value, pane: &str| -> [f64; 4] {
        let f = &s["panes"][pane]["frame"];
        [0, 1, 2, 3].map(|i| f[i].as_f64().unwrap_or(-1.))
    };
    let mut pane_grid_report = json!({"space": grid, "panes": [grid_a, grid_b, grid_c], "menu": menu_ids, "swap": {"from": a, "to": c}, "popped_card": popped_card_report, "tray": tray_report,
        "dock": {"second": frame(&docked, &grid_b), "first": frame(&docked, &grid_a)}, "moved_to": new_space});
    pane_grid_report["zoom"] = zoom_report;
    pane_grid_report["card_drops"] = card_drops_report;
    pane_grid_report["header"] = header_report;
    let debug_report = json!({"port": debug.port, "unauthorized": unauthorized, "origin_refused": origin_refused, "unknown_route": missing, "state_keys": state_keys,
        "sleep": sleep_row, "lists_in_5s": lists_seen, "card_rows": card_rows, "snapshot_bytes": snapshot_bytes, "stopped": stopped, "front_refused_hidden": front_refused});
    drop(debug);
    let (run, server_updated_report, identities_before, layouts_before_restart, done, request) = older_server(run, native_panes.clone(), cx).await?;
    let (run, server_lifecycle_report, saw_down, down_reason, banner_while_down, typed_after, identities_after, banner_after, final_status) = server_lifecycle_and_restart(run, native_panes.clone(), terms.clone(), webs.clone(), done.clone(), request.clone(), identities_before.clone(), layouts_before_restart.clone(), cx).await?;
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // From the client's state: a native pane's view frame, a terminal's body and the grid it drew.
    let per_pane = |s: &Value| -> Value {
        let mut panes: serde_json::Map<_, _> = native_panes.iter().map(|(id, kind)| (id.clone(), json!({"kind":kind,"frame":s["panes"][id.as_str()]["bridge"]["frame_top"]}))).collect();
        panes.extend(terms.iter().map(|t| (t.to_string(), json!({"kind":"terminal","body":s["panes"][t.as_str()]["terminal"]["body"],"grid":last_grid(s,t)}))));
        panes.into()
    };
    let mut report = json!({
        "host_pid": std::process::id(), "layouts_received": layouts, "first_layout": first,
        "native_panes": native_panes, "loaded_at_start": loaded["panes"],
        "native_aligned_with_panes": aligned, "own_session_only": own,
        "keyboard": {"clicked": target, "click": click, "focused": focused, "typed_viewport": viewport(&typed, target), "leaked_to_first": leaked},
        "before": per_pane(&before_state),
        "drag": {"split": split, "from": start, "to": moved, "parent": [parent.x, parent.y, parent.w, parent.h],
            "after": per_pane(&after_status), "layout_after": after_drag, "ratio_saved_by_wheeld": saved, "steps": drag_steps, "settled": drag_settled, "window_resize": window_resize},
        "external_ratio_change": {"cli_exit": status.code(), "ratio_command": 0.3, "layout": external, "panes": per_pane(&external_status)},
        "sessions_windows": sessions_windows,
        "agent": agent_report,
        "chat_lines": chat_lines_report,
        "markdown": markdown_report,
        "chat_links": links_report,
        "footer": footer_report,
        "status": status_report,
        "web": web_report,
        "browser": browser_report,
        "commands": commands_report,
        "settings": settings_report,
        "notices": notices_report,
        "debug": debug_report,
        "sidebar": sidebar_report,
        "title_row": title_report,
        "pane_grid": pane_grid_report,
        "windows": windows_report,
        "little_windows": little_report,
        "server_updated": server_updated_report,
        "server_lifecycle": server_lifecycle_report,
        "restart": {"saw_down": saw_down, "down_reason": down_reason, "banner_while_down": banner_while_down, "layouts_before": layouts_before_restart,
            "layouts_after": layouts, "views_before": identities_before, "views_after": identities_after,
            "terminal_viewport_after": viewport(&typed_after, terms[0]), "banner_after": banner_after},
        "final": {"visible": final_status["visible"], "key_window": final_status["key_window"], "app_active": final_status["app_active"], "errors": final_status["errors"]},
    });
    report["inline_image"] = image_report;
    report["text_fields"] = fields_report;
    report["mermaid"] = mermaid_report;
    report["chart"] = chart_report;
    report["cards"] = cards_report;
    report["mirrors"] = mirrors_report;
    report["plugin_panes"] = plugin_panes_report;
    // Past the one `json!` the recursion limit allows.
    report["terminal"] = terminal_report;
    report["perms"] = perms_report;
    report["composer"] = composer_report;
    report["composer"]["attachment_path_in_message"] = attachments_report["attachment_path_in_message"].clone();
    report["composer"]["attachments"] = attachments_report;
    report["composer"]["dictation"] = dictation_report;
    report["composer"]["voice"] = voice_report;
    report["conversations"] = conversations_report;
    report["conversations"]["fork_rows"] = json!(fork_rows);
    report["conversations"]["fork"] = fork_report;
    report["running"] = running_report;
    report["running"]["full_view"] = running_full_report;
    report["running"]["workflow"] = running_workflow_report;
    report["running"]["steps"] = steps_report;
    report["message_menu"] = message_menu_report;
    report["scroll"] = scroll_report;
    // Last: it closes every window.
    report["menu_bar"] = menu_bar_check(&agent_name, &mut connection, &mut layouts, window, &output, cx).await?;
    Ok(report)
}

async fn connect_fixture(output: PathBuf, cx: &mut AsyncApp) -> Result<(Run, PathBuf)> {
    let endpoint = Endpoint::new(&default_url(), &default_token_file())?;
    let mut connection = Connection::shared(&endpoint);
    // The windows are saved as the app saves them (saved.rs), to a file of the check's own.
    let saved_file = output.join("saved-windows.json");
    let _ = std::fs::remove_file(&saved_file);
    cx.update(|app| wheel_gpui::saved::start(app, Some(saved_file.clone()), true, true, true));
    let window = cx.update(|app| wheel_gpui::create_window(app, connection.send.clone(), endpoint, None, std::env::var("WHEEL_CLIENT_SPACE").ok(), true, wheel_gpui::Opening::Main, None))?;
    let native = window.update(cx, |c, _, _| c.native())?;
    let markers: Value = serde_json::from_str(&std::env::var("WHEEL_CLIENT_MARKERS")?)?;
    let mut layouts = 0usize;
    pump(&mut connection, 1500, &mut layouts, window, cx).await?;
    ensure!(layouts > 0, "no layout received from wheeld");
    draw(window, None, cx)?;
    Ok((Run { connection, layouts, window, native, markers, output }, saved_file))
}

async fn check_settings(output: PathBuf, cx: &mut AsyncApp) -> Result<Value> {
    let (run, _) = connect_fixture(output, cx).await?;
    let cli = std::env::var("WHEEL_CLIENT_CLI")?;
    let (_, report) = settings_window(run, cli, cx).await?;
    Ok(report)
}

/// Layout from wheeld, one native view per web and browser pane on its body, each terminal pane
/// drawn by GPUI on its body with its own session, keyboard focus by a click, a dropped path and
/// the `terminal.*` settings restyling the terminal.
async fn layout_and_terminals(output: PathBuf, cx: &mut AsyncApp) -> Result<(Run, Value, Vec<(String, String)>, Vec<String>, Value, Value, Value, Vec<(String, Rect)>, Vec<(String, bool)>, Vec<(String, bool, bool)>, [f64; 2], Value, Value, bool, Value, PathBuf)> {
    let (Run { mut connection, mut layouts, window, native, markers, output }, saved_file) = connect_fixture(output, cx).await?;
    let snapshot = |cx: &mut AsyncApp| window.update(cx, |c, _, _| {
        let (leaves, dividers) = c.scene();
        json!({"leaves":leaves.iter().map(|p| json!({"id":p.leaf.id,"kind":p.leaf.kind,"label":p.leaf.label,"rect":[p.rect.x,p.rect.y,p.rect.w,p.rect.h],
            "native":c.native_panes.contains(&p.leaf.id)})).collect::<Vec<_>>(),
          "dividers":dividers.iter().map(|d| json!({"split":d.split,"horizontal":d.horizontal,"rect":[d.rect.x,d.rect.y,d.rect.w,d.rect.h]})).collect::<Vec<_>>()})
    });
    let first = snapshot(cx)?;
    let native_panes: Vec<(String, String)> = window.update(cx, |c, _, _| {
        let (leaves, _) = c.scene();
        leaves.iter().filter(|p| c.native_panes.contains(&p.leaf.id)).map(|p| (p.leaf.id.clone(), p.leaf.kind.clone())).collect()
    })?;
    let terminals: Vec<String> = window.update(cx, |c, _, _| c.scene().0.into_iter().filter(|p| p.leaf.kind == "terminal").map(|p| p.leaf.id).collect())?;
    let webs: Vec<&String> = native_panes.iter().filter(|p| p.1 == "web").map(|p| &p.0).collect();
    let terms: Vec<&String> = terminals.iter().collect();
    ensure!(native_panes.iter().any(|p| p.1 == "browser"), "the browser pane has no native view: {native_panes:?}");
    ensure!(webs.len() >= 2 && terms.len() >= 2, "fixture needs two web and two terminal panes: native {native_panes:?}, terminals {terminals:?}");
    // GPUI draws the terminals: none has a native view.
    ensure!(!native_panes.iter().any(|p| p.1 == "terminal"), "a terminal pane has a native view: {native_panes:?}");
    // Each web pane has its own view, loaded by the client itself; each terminal its replayed screen.
    let loaded = wait(&native, "pages", |s| webs.iter().all(|w| web_ready(s, w)), cx).await?;
    until_state(&mut connection, &mut layouts, window, "the terminals' markers", |s| {
        terms.iter().all(|t| viewport(s, t).contains(markers[t.as_str()].as_str().unwrap_or("?")))
    }, cx).await?;
    draw(window, None, cx)?;
    pump(&mut connection, 500, &mut layouts, window, cx).await?;
    draw(window, Some(output.join("client-before.png")), cx)?;
    shot(&native, &output.join("before"), cx).await?;
    let before = native.status();
    let before_state = client_state(window, cx)?;
    // Every native view sits on its pane's body, and every terminal draws on its pane's body.
    let rects = window.update(cx, |c, _, _| c.scene().0.into_iter().map(|p| (p.leaf.id, p.rect)).collect::<Vec<_>>())?;
    let rect_of = |id: &str| rects.iter().find(|r| r.0 == id).unwrap().1;
    let mut aligned: Vec<(String, bool)> = native_panes.iter().map(|(id, kind)| (id.clone(), on_body(frame(&before, id), rect_of(id), kind))).collect();
    aligned.extend(terms.iter().map(|t| {
        let body = &before_state["panes"][t.as_str()]["terminal"]["body"];
        (t.to_string(), drawn_on_body([0, 1, 2, 3].map(|i| body[i].as_f64().unwrap_or(-1.)), rect_of(t)))
    }));
    let bodies: Vec<(String, Value, [f32; 4])> = terms.iter().map(|t| (t.to_string(), before_state["panes"][t.as_str()]["terminal"]["body"].clone(), { let r = rect_of(t); [r.x, r.y, r.w, r.h] })).collect();
    ensure!(aligned.iter().all(|a| a.1), "native views or terminals not on their panes: {aligned:?}; terminal bodies and pane rects: {bodies:?}");
    // Terminals are separate sessions: each shows only its own marker.
    let own: Vec<(String, bool, bool)> = terms.iter().map(|t| {
        let others = terms.iter().filter(|o| o != &t).any(|o| viewport(&before_state, t).contains(markers[o.as_str()].as_str().unwrap()));
        (t.to_string(), viewport(&before_state, t).contains(markers[t.as_str()].as_str().unwrap()), !others)
    }).collect();
    ensure!(own.iter().all(|o| o.1 && o.2), "terminal sessions mixed: {own:?}");
    // A click gives the second terminal keyboard focus; keys reach only its PTY.
    let target = terms[1];
    let r = rect_of(target);
    let click = [f64::from(r.x + r.w / 2.), f64::from(r.y + r.h / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":click}));
    native.call(json!({"op":"post_mouse","kind":"up","point":click}));
    let focused = match until_state(&mut connection, &mut layouts, window, "the clicked terminal holding the keyboard", |s| s["panes"][target.as_str()]["terminal"]["focused"] == true, cx).await {
        Ok(s) => s["panes"][target.as_str()]["terminal"]["focused"].clone(),
        Err(_) => client_state(window, cx)?["panes"][target.as_str()]["terminal"]["focused"].clone(),
    };
    native.call(json!({"op":"post_key","text":"k","code":40}));
    native.call(json!({"op":"post_key","text":"\r","code":36}));
    let typed = until_state(&mut connection, &mut layouts, window, "typed key in second terminal", |s| viewport(s, target).contains("PTY:k"), cx).await?;
    let leaked = viewport(&typed, terms[0]).contains("PTY:k");
    ensure!(focused == true && !leaked, "keyboard focus: focused={focused} leaked_to_first={leaked}");
    // A dropped file's path reaches the PTY of the terminal it lands on, shell-escaped (the drag
    // itself needs a real pointer, so the check drops through the debug route), and the
    // `terminal.*` settings restyle the terminal live with the shell still running.
    let dropped = route(window, "/term/drop", &[("pane", target.as_str())], &json!(["/tmp/a b(1).txt", "/tmp/c"]).to_string(), cx).await?;
    native.call(json!({"op":"post_key","text":"\r","code":36}));
    let drop_line = r"PTY:/tmp/a\ b\(1\).txt /tmp/c";
    let after_drop = until_state(&mut connection, &mut layouts, window, "a dropped file's path in the terminal", |s| viewport(s, target).contains(drop_line), cx).await?;
    ensure!(dropped["dropped"] == true, "the drop pasted nothing: {dropped}");
    let other_term = terms.iter().copied().find(|t| *t != target).unwrap();
    ensure!(!viewport(&after_drop, other_term).contains("/tmp/c"), "the other terminal got the typed text: {}", viewport(&after_drop, other_term));
    let term_cli = std::env::var("WHEEL_CLIENT_CLI")?;
    let term_config = |args: &[&str]| -> Result<std::process::Output> {
        Ok(std::process::Command::new(&term_cli).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "config"]).args(args).output()?)
    };
    let look_of = |s: &Value, t: &str| { let t = &s["panes"][t]["terminal"]; json!({"font_family": t["font_family"], "font_size": t["font_size"], "theme": t["theme"], "cursor": t["cursor"], "cursor_blink": t["cursor_blink"], "dark": t["dark"]}) };
    let is_look = |s: &Value, size: f64, theme: &str, cursor: &str| { let t = &s["panes"][target.as_str()]["terminal"]; t["font_size"].as_f64() == Some(size) && t["theme"] == theme && t["cursor"] == cursor };
    let status_before_look = client_state(window, cx)?;
    let look_before = look_of(&status_before_look, target);
    let columns_before = last_grid(&status_before_look, target)[0].as_u64().unwrap_or(0);
    ensure!(is_look(&status_before_look, 14., "standard", "block"), "the terminal's look before any terminal.* setting: {look_before}");
    let dark = look_before["dark"] == true;
    let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let look_dir = output.join("terminal-look");
    let _ = std::fs::remove_dir_all(&look_dir);
    std::fs::create_dir_all(&look_dir)?;
    // The terminal's pixels are GPUI's: its picture is the window's, cut to the pane.
    let default_bg = terminal_picture(window, target, &look_dir.join(format!("{target}-terminal-default.png")), cx)?;
    ensure!(!dark || default_bg == [0x21, 0x21, 0x21], "the dark standard terminal's background is {}, not #212121", hex(default_bg));
    for (key, value) in [("terminal.font.size", "18"), ("terminal.theme", "gruvbox"), ("terminal.cursor.style", "bar")] {
        let set = term_config(&["set", key, value, "--machine"])?;
        ensure!(set.status.success(), "config set {key} failed: {}", String::from_utf8_lossy(&set.stderr));
    }
    // The terminal took the new font when its grid has fewer columns.
    let restyled = until_state(&mut connection, &mut layouts, window, &format!("the terminal.* settings restyling the terminal (grid {columns_before} columns before)"), |s| {
        let columns = last_grid(s, target)[0].as_u64().unwrap_or(0);
        is_look(s, 18., "gruvbox", "bar") && columns > 0 && columns < columns_before
    }, cx).await?;
    let look_png = look_dir.join(format!("{target}-terminal.png"));
    let restyled_bg = terminal_picture(window, target, &look_png, cx)?;
    ensure!(look_png.exists(), "the restyled terminal never drew a picture");
    ensure!(!dark || restyled_bg == [0x28, 0x28, 0x28], "the dark gruvbox terminal's background is {}, not #282828", hex(restyled_bg));
    native.call(json!({"op":"post_key","text":"s","code":1}));
    native.call(json!({"op":"post_key","text":"\r","code":36}));
    until_state(&mut connection, &mut layouts, window, "the restyled terminal still answering", |s| viewport(s, target).contains("PTY:s"), cx).await?;
    for key in ["terminal.font.size", "terminal.theme", "terminal.cursor.style"] {
        let unset = term_config(&["unset", key, "--machine"])?;
        ensure!(unset.status.success(), "config unset {key} failed: {}", String::from_utf8_lossy(&unset.stderr));
    }
    let unset_status = until_state(&mut connection, &mut layouts, window, "unsetting the terminal.* settings putting the standard look back", |s| is_look(s, 14., "standard", "block"), cx).await?;
    let look_after = look_of(&unset_status, target);
    let terminal_report = json!({"dropped": dropped, "drop_line": drop_line, "target_viewport": viewport(&after_drop, target),
        "other_viewport": viewport(&after_drop, other_term), "look_before": look_before, "look_restyled": look_of(&restyled, target),
        "look_after": look_after, "background": {"dark": dark, "standard": hex(default_bg), "gruvbox": hex(restyled_bg)},
        "grids": terms.iter().map(|t| (t.to_string(), last_grid(&restyled, t))).collect::<serde_json::Map<_, _>>()});
    Ok((Run { connection, layouts, window, native, markers, output }, first, native_panes, terminals, loaded, before, before_state, rects, aligned, own, click, focused, typed, leaked, terminal_report, saved_file))
}

/// Command-] and command-[ move the keyboard; a divider drag and a window resize hold the
/// terminals' sizes until they end; another client's ratio change is followed.
async fn focus_and_resizes(run: Run, terms: Vec<&String>, target: &String, cx: &mut AsyncApp) -> Result<(Run, String, Rect, [f64; 2], [f64; 2], Vec<Value>, Value, Vec<Value>, Value, Value, Option<f64>, std::process::ExitStatus, Value, Value, String)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let snapshot = |cx: &mut AsyncApp| window.update(cx, |c, _, _| {
        let (leaves, dividers) = c.scene();
        json!({"leaves":leaves.iter().map(|p| json!({"id":p.leaf.id,"kind":p.leaf.kind,"label":p.leaf.label,"rect":[p.rect.x,p.rect.y,p.rect.w,p.rect.h],
            "native":c.native_panes.contains(&p.leaf.id)})).collect::<Vec<_>>(),
          "dividers":dividers.iter().map(|d| json!({"split":d.split,"horizontal":d.horizontal,"rect":[d.rect.x,d.rect.y,d.rect.w,d.rect.h]})).collect::<Vec<_>>()})
    });
    // Command-] from the focused terminal (drawn by GPUI) moves the keyboard to the next pane in
    // layout order, and command-[ moves it back.
    let order: Vec<(String, String)> = window.update(cx, |c, _, _| c.scene().0.into_iter().map(|p| (p.leaf.id, p.leaf.kind)).collect())?;
    let at = order.iter().position(|p| p.0 == *target).unwrap();
    let next = order[(at + 1) % order.len()].clone();
    let term_focused = |s: &Value, pane: &str| s["panes"][pane]["terminal"]["focused"] == true;
    native.call(json!({"op":"post_key","text":"]","code":30,"command":true}));
    tick(cx, 300).await;
    draw(window, None, cx)?;
    let (after, after_state) = (native.status(), client_state(window, cx)?);
    let client_focus = window.update(cx, |c, _, _| c.focus.current.clone())?;
    let next_has_it = match next.1.as_str() {
        "web" | "browser" => after["panes"][next.0.as_str()]["focused"] == true,
        "terminal" => term_focused(&after_state, &next.0),
        _ => after["root_focused"] == true,
    };
    ensure!(client_focus.as_deref() == Some(next.0.as_str()) && next_has_it && !term_focused(&after_state, target),
        "command-] moved focus to {client_focus:?}, wanted {next:?}: native {after}, terminal {}", after_state["panes"][target.as_str()]["terminal"]);
    native.call(json!({"op":"post_key","text":"[","code":33,"command":true}));
    tick(cx, 300).await;
    draw(window, None, cx)?;
    let back = client_state(window, cx)?;
    let back_focus = window.update(cx, |c, _, _| c.focus.current.clone())?;
    ensure!(back_focus.as_deref() == Some(target.as_str()) && term_focused(&back, target), "command-[ moved focus to {back_focus:?}, terminal {}", back["panes"][target.as_str()]["terminal"]);
    // Drag the first divider between columns with NSEvents the GPUI view receives.
    let (split, bar, parent) = window.update(cx, |c, _, _| {
        let (_, dividers) = c.scene();
        let d = dividers.iter().find(|d| d.horizontal).unwrap();
        (d.split.clone(), d.rect, d.parent)
    })?;
    let start = [f64::from(bar.x + bar.w / 2.), f64::from(bar.y + bar.h / 2.)];
    let moved = [start[0] + 140., start[1]];
    // While the divider is under the pointer, no terminal sends a size: every step is drawn and
    // reported, and only the grid each terminal ends at goes to wheeld once the drag lets go.
    let sent_of = |s: &Value| terms.iter().map(|t| sent_grids(s, t)).collect::<Vec<_>>();
    let held_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.state_json()["grid_motion"].clone());
    let before_drag = client_state(window, cx)?;
    let sent_before_drag = sent_of(&before_drag);
    native.call(json!({"op":"post_mouse","kind":"down","point":start}));
    let mut drag_steps = vec![];
    for step in 1..=5 {
        let at = [start[0] + 140. * f64::from(step) / 5., start[1]];
        native.call(json!({"op":"post_mouse","kind":"drag","point":at}));
        pump(&mut connection, 50, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        pump(&mut connection, 250, &mut layouts, window, cx).await?;
        let mid = client_state(window, cx)?;
        let motion = held_now(cx)?;
        ensure!(motion["resizes_held"] == true && motion["dragging_divider"] == true && sent_of(&mid) == sent_before_drag,
            "divider drag step {step}: held {motion}, sent {:?} before {sent_before_drag:?}", sent_of(&mid));
        drag_steps.push(json!({"at": at, "grids": terms.iter().map(|t| last_grid(&mid, t)).collect::<Vec<_>>()}));
    }
    native.call(json!({"op":"post_mouse","kind":"up","point":moved}));
    pump(&mut connection, 1500, &mut layouts, window, cx).await?;
    draw(window, None, cx)?;
    pump(&mut connection, 800, &mut layouts, window, cx).await?;
    // Each terminal the drag resized sent once, the grid it reported last; the others sent nothing.
    let drag_settled = settled_once(&client_state(window, cx)?, &terms, &sent_before_drag, &before_drag, "the divider drag")?;
    ensure!(held_now(cx)?["resizes_held"] == false, "the divider drag left the resizes held");
    // A window edge dragged, smaller and back: AppKit's live resize, stood in for by the debug
    // route, holds the terminals' sizes like a divider drag; its end sends each grid once.
    let window_size = window.update(cx, |_, w, _| w.viewport_size())?;
    let mut window_resize = vec![];
    for (what, from, to) in [("the window shrinking", 0., -180.), ("the window growing back", -180., 0.)] {
        let before = client_state(window, cx)?;
        let sent_before = sent_of(&before);
        let begun = route(window, "/live_resize", &[("on", "true")], "", cx).await?;
        ensure!(begun["held"] == true, "{what}: the live resize did not hold the resizes: {begun}");
        for step in 1..=3 {
            let w: f32 = from + (to - from) * step as f32 / 3.;
            window.update(cx, |_, win, _| win.resize(gpui::size(window_size.width + gpui::px(w), window_size.height)))?;
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            draw(window, None, cx)?;
            pump(&mut connection, 250, &mut layouts, window, cx).await?;
            let mid = client_state(window, cx)?;
            ensure!(mid["live_resize"] == true && mid["grid_motion"]["resizes_held"] == true && sent_of(&mid) == sent_before,
                "{what} step {step}: live_resize {} resizes_held {}, sent {:?} before {sent_before:?}", mid["live_resize"], mid["grid_motion"]["resizes_held"], sent_of(&mid));
        }
        let ended = route(window, "/live_resize", &[("on", "false")], "", cx).await?;
        ensure!(ended["held"] == false, "{what}: the live resize's end left the resizes held: {ended}");
        draw(window, None, cx)?;
        pump(&mut connection, 800, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        let settled_state = client_state(window, cx)?;
        let settled = settled_once(&settled_state, &terms, &sent_before, &before, what)?;
        ensure!(settled_state["live_resize"] == false && settled_state["grid_motion"]["resizes_held"] == false, "{what} left the window resizing: live_resize {}, grid_motion {}", settled_state["live_resize"], settled_state["grid_motion"]);
        window_resize.push(json!({"what": what, "width": window.update(cx, |_, w, _| f32::from(w.viewport_size().width))?, "terminals": settled}));
    }
    ensure!(window.update(cx, |_, w, _| w.viewport_size())? == window_size, "the window did not come back to its size");
    let after_drag = snapshot(cx)?;
    let after_status = client_state(window, cx)?;
    draw(window, Some(output.join("client-dragged.png")), cx)?;
    shot(&native, &output.join("dragged"), cx).await?;
    window.update(cx, |c, _, _| c.request_status(2))?;
    pump(&mut connection, 800, &mut layouts, window, cx).await?;
    let saved = window.update(cx, |c, _, _| c.tree_ratio(&split))?;
    // Another client changes the same split: this one follows the broadcast.
    let cli = std::env::var("WHEEL_CLIENT_CLI")?;
    let status = std::process::Command::new(&cli)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "pane", "ratio", &split, "0.3"])
        .status()?;
    pump(&mut connection, 1500, &mut layouts, window, cx).await?;
    draw(window, None, cx)?;
    pump(&mut connection, 500, &mut layouts, window, cx).await?;
    let external = snapshot(cx)?;
    let external_status = client_state(window, cx)?;
    draw(window, Some(output.join("client-external.png")), cx)?;
    shot(&native, &output.join("external"), cx).await?;
    Ok((Run { connection, layouts, window, native, markers, output }, split, parent, start, moved, drag_steps, drag_settled, window_resize, after_drag, after_status, saved, status, external, external_status, cli))
}

/// The agent pane: a typed message reaches wheeld and the fake agent's turns come back as rows.
async fn agent_turns(run: Run, rects: Vec<(String, Rect)>, cx: &mut AsyncApp) -> Result<(Run, String, String, Rect, String, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // The agent pane: a message typed into its composer reaches wheeld, and the fake agent's
    // turns come back as rows: tool calls with their statuses, a thought, an edit's path.
    let agent_pane = std::env::var("WHEEL_CLIENT_AGENT_PANE")?;
    let agent_name = std::env::var("WHEEL_CLIENT_AGENT")?;
    let agent_rect = rects.iter().find(|r| r.0 == agent_pane).map(|r| r.1).ok_or_else(|| anyhow::anyhow!("no agent pane {agent_pane} in the layout"))?;
    let agent_body = [f64::from(agent_rect.x + agent_rect.w / 2.), f64::from(agent_rect.y + agent_rect.h / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":agent_body}));
    native.call(json!({"op":"post_mouse","kind":"up","point":agent_body}));
    tick(cx, 300).await;
    ensure!(window.update(cx, |c, _, _| c.focus.current.clone())?.as_deref() == Some(agent_pane.as_str()), "clicking the agent pane did not focus it");
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    let attached = rows(cx)?;
    ensure!(attached.0 == "ready", "the agent pane did not attach to a ready agent: state {:?}", attached.0);
    // The chat's lines (wheel-y7ms.3) as drawn, and the shared library's for the same rows, by
    // kind and rows: the words of a running line change with the clock.
    let shape = |v: &Value| v.as_array().map(|a| a.iter().map(|l| (l["item"].clone(), l["rows"].clone())).collect::<Vec<_>>()).unwrap_or_default();
    let line_shapes = |cx: &mut AsyncApp| window.update(cx, |c, _, _| {
        let t = &c.transcripts[&agent_name];
        let library = serde_json::to_value(wheel_chat::chat_lines(t.chat_rows(), wheel_chat::ChatLayout::default(), t.busy(), wheel_gpui::transcript::now_secs())).unwrap_or_default();
        (shape(&c.state_json()["chat_lines"][agent_name.as_str()]), shape(&library), t.busy())
    });
    draw(window, None, cx)?;
    let (drawn_at_attach, library_at_attach, _) = line_shapes(cx)?;
    ensure!(drawn_at_attach == library_at_attach && (!attached.1.is_empty() || drawn_at_attach.is_empty()), "the attached chat draws {drawn_at_attach:?}, the library {library_at_attach:?}");
    type_line(&native, "show tools", cx).await;
    let mut tool_rows = 0usize;
    let mut failed_rows = 0usize;
    let mut thought_rows = 0usize;
    let mut sent_row = false;
    let mut turn_state = String::new();
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let (state, rows) = rows(cx)?;
        sent_row = rows.iter().any(|r| matches!(&r.kind, Kind::User { text, queued: false } if text == "show tools"));
        tool_rows = rows.iter().filter(|r| matches!(r.kind, Kind::Tool { .. })).count();
        failed_rows = rows.iter().filter(|r| matches!(&r.kind, Kind::Tool { status, .. } if status == "failed")).count();
        thought_rows = rows.iter().filter(|r| matches!(r.kind, Kind::Thought(_))).count();
        turn_state = state;
        if sent_row && tool_rows >= 11 && turn_state == "ready" && rows.iter().all(|r| !r.open) {
            break;
        }
    }
    ensure!(sent_row && tool_rows == 11 && failed_rows == 1 && thought_rows == 1 && turn_state == "ready",
        "show tools turn: sent_row={sent_row} tool_rows={tool_rows} failed_rows={failed_rows} thought_rows={thought_rows} state={turn_state}");
    let cli_path = std::env::var("WHEEL_CLIENT_CLI")?;
    let read = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "read", &agent_pane])
        .output()?;
    let read_text = String::from_utf8_lossy(&read.stdout).to_string();
    let sent_seen_by_wheeld = read_text.contains("show tools");
    ensure!(sent_seen_by_wheeld, "wheeld's transcript lacks the typed message: {read_text}{}", String::from_utf8_lossy(&read.stderr));
    let rows_before_diff = rows(cx)?.1.len();
    type_line(&native, "diff", cx).await;
    let mut diff_paths: Vec<String> = vec![];
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let (state, rows) = rows(cx)?;
        // Only the diff turn's rows: the earlier turn edited files of its own.
        diff_paths = rows.iter().skip(rows_before_diff).filter_map(|r| match &r.kind { Kind::Tool { content, .. } => Some(ToolRow::diff_paths(content)), _ => None }).flatten().collect();
        if !diff_paths.is_empty() && state == "ready" {
            break;
        }
    }
    ensure!(diff_paths == ["src/a.rs"], "the diff turn's edited path: {diff_paths:?}");
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-agent.png")), cx)?;
    let state_after = rows(cx)?.0;
    let agent_report = json!({"pane": agent_pane, "agent": agent_name, "sent_seen_by_wheeld": sent_seen_by_wheeld, "tool_rows": tool_rows, "failed_rows": failed_rows,
        "thought_rows": thought_rows, "attach_lines": drawn_at_attach.len(), "diff_paths": diff_paths, "state_after": state_after, "rows_total": rows(cx)?.1.len()});
    Ok((Run { connection, layouts, window, native, markers, output }, agent_pane, agent_name, agent_rect, cli_path, agent_report))
}

/// The chat's lines (wheel-y7ms.3): after `agent_turns`, the lines `/state` lists are the ones the
/// shared `wheel-chat` library lays the transcript out into; each turn's work folds into a
/// "Worked for" line with its reasoning inside, the edit turn ends with its card, a press opens a
/// work line, and the `chat.*` settings change what the chat draws.
async fn chat_lines(run: Run, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let config = |args: &[&str]| -> Result<()> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "config"]).args(args).output()?;
        ensure!(out.status.success(), "wheel config {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(())
    };
    let drawn = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.state_json()["chat_lines"][agent_name.as_str()].clone());
    let library = |layout: wheel_chat::ChatLayout, cx: &mut AsyncApp| window.update(cx, |c, _, _| {
        let t = &c.transcripts[&agent_name];
        serde_json::to_value(wheel_chat::chat_lines(t.chat_rows(), layout, t.busy(), wheel_gpui::transcript::now_secs())).unwrap_or_default()
    });
    let lines_of = |v: &Value, item: &str| v.as_array().map(|a| a.iter().filter(|l| l["item"] == item).cloned().collect::<Vec<_>>()).unwrap_or_default();
    let standard = wheel_chat::ChatLayout::default();
    draw(window, None, cx)?;
    let first = drawn(cx)?;
    ensure!(first == library(standard, cx)?, "the drawn lines {first} are not the library's {}", library(standard, cx)?);
    let work = lines_of(&first, "work");
    ensure!(work.len() == 2 && work.iter().all(|l| l["words"].as_str().is_some_and(|w| w.starts_with("Worked for "))), "each turn's work is one Worked for line: {work:?}");
    let thoughts = window.update(cx, |c, _, _| c.transcripts[&agent_name].rows.iter().enumerate().filter(|(_, r)| matches!(r.kind, Kind::Thought(_))).map(|(i, _)| i as u64).collect::<Vec<_>>())?;
    ensure!(thoughts.iter().all(|i| work.iter().any(|l| l["rows"].as_array().is_some_and(|r| r.iter().any(|x| x.as_u64() == Some(*i))))), "the reasoning rows {thoughts:?} sit outside the work lines {work:?}");
    let edits = lines_of(&first, "edits");
    // Both turns edit files: the tools turn two, the diff turn one.
    ensure!(edits.len() == 2 && edits[0]["words"].as_str().is_some_and(|w| w.starts_with("Edited 2 files")) && edits[1]["words"].as_str().is_some_and(|w| w.starts_with("Edited 1 file")),
        "each turn that edited files ends with its edits card: {edits:?}");
    ensure!(first.as_array().and_then(|a| a.last()).is_some_and(|l| l["item"] == "edits"), "the edits card is not the chat's last line: {first}");
    draw(window, Some(output.join("client-chat-lines.png")), cx)?;
    // A press on the diff turn's work line opens it onto its calls, and a second closes it.
    let host = work[1]["rows"][0].as_u64().unwrap_or_default();
    let name = format!("line:{host}");
    window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, host as usize);
        cx.notify();
    })?;
    let mut closed = None;
    for _ in 0..20 {
        draw(window, None, cx)?;
        closed = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &name))?;
        if closed.is_some() {
            break;
        }
    }
    let closed = closed.ok_or_else(|| anyhow::anyhow!("{name} was not drawn"))?;
    press_named(&native, window, &agent_name, &name, cx).await?;
    draw(window, None, cx)?;
    let opened = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &name))?.ok_or_else(|| anyhow::anyhow!("{name} was not drawn once open"))?;
    ensure!(opened.3 > closed.3 + 20., "pressing the work line did not open it: {closed:?} then {opened:?}");
    // A call inside the opened line opens onto what the agent sent with it and its diff. The
    // fixture's chat shows little more than one line, so the column scrolls the call up to where
    // the line's head was, which is in view.
    let below = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("edit:{host}")))?.ok_or_else(|| anyhow::anyhow!("the opened work line drew no edit call for row {host}"))?;
    window.update(cx, |c, _, cx| {
        c.scroll_column(&agent_name, Some(f64::from(below.1 - opened.1)), None);
        cx.notify();
    })?;
    draw(window, None, cx)?;
    draw(window, None, cx)?;
    let call = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("edit:{host}")))?.ok_or_else(|| anyhow::anyhow!("the edit call for row {host} went when the column scrolled"))?;
    ensure!((call.1 - opened.1).abs() < 2., "scrolling by {} put the edit call at {call:?}, not at the line's head {opened:?}", below.1 - opened.1);
    let cp = [f64::from(call.0 + call.2 / 2.), f64::from(call.1 + 14.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":cp}));
    native.call(json!({"op":"post_mouse","kind":"up","point":cp}));
    tick(cx, 150).await;
    draw(window, None, cx)?;
    draw(window, None, cx)?;
    let call_open = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("edit:{host}")))?.ok_or_else(|| anyhow::anyhow!("the edit call for row {host} went once pressed"))?;
    ensure!(call_open.3 > call.3 + 20., "pressing the edit call did not open it: {call:?} then {call_open:?}");
    draw(window, Some(output.join("client-chat-lines-open.png")), cx)?;
    native.call(json!({"op":"post_mouse","kind":"down","point":cp}));
    native.call(json!({"op":"post_mouse","kind":"up","point":cp}));
    tick(cx, 150).await;
    window.update(cx, |c, _, cx| {
        c.scroll_column(&agent_name, Some(f64::from(opened.1 - below.1)), None);
        cx.notify();
    })?;
    draw(window, None, cx)?;
    draw(window, None, cx)?;
    let opened = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &name))?.ok_or_else(|| anyhow::anyhow!("{name} was not drawn"))?;
    let p = [f64::from(opened.0 + opened.2 / 2.), f64::from(opened.1 + 14.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":p}));
    native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    tick(cx, 150).await;
    draw(window, None, cx)?;
    draw(window, None, cx)?;
    let shut = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &name))?.ok_or_else(|| anyhow::anyhow!("{name} was not drawn once closed"))?;
    ensure!((shut.3 - closed.3).abs() < 1., "a second press did not close the work line: {closed:?} then {shut:?}");
    // The chat.* settings: a work line that counts its calls, then a line per call.
    config(&["set", "chat.work.summary", "counts", "--machine"])?;
    let counts = wheel_chat::ChatLayout { work_summary: wheel_chat::WorkSummary::Counts, ..standard };
    let counted = until_state(&mut connection, &mut layouts, window, "chat.work.summary counts", |s| {
        let lines = &s["chat_lines"][agent_name.as_str()];
        lines_of(lines, "work").iter().all(|l| l["words"].as_str().is_some_and(|w| !w.starts_with("Worked for ")))
    }, cx).await?["chat_lines"][agent_name.as_str()].clone();
    ensure!(counted == library(counts, cx)?, "under chat.work.summary counts the drawn lines {counted} are not the library's");
    config(&["set", "chat.tools.summary", "each", "--machine"])?;
    let each = wheel_chat::ChatLayout { tools: wheel_chat::ToolSummary::Each, ..counts };
    let apart = until_state(&mut connection, &mut layouts, window, "chat.tools.summary each", |s| lines_of(&s["chat_lines"][agent_name.as_str()], "work").is_empty(), cx).await?["chat_lines"][agent_name.as_str()].clone();
    ensure!(apart == library(each, cx)?, "under chat.tools.summary each the drawn lines {apart} are not the library's");
    draw(window, Some(output.join("client-chat-lines-each.png")), cx)?;
    config(&["unset", "chat.tools.summary", "--machine"])?;
    config(&["unset", "chat.work.summary", "--machine"])?;
    let back = until_state(&mut connection, &mut layouts, window, "the chat.* settings unset", |s| lines_of(&s["chat_lines"][agent_name.as_str()], "work").iter().filter(|l| l["words"].as_str().is_some_and(|w| w.starts_with("Worked for "))).count() == 2, cx).await?["chat_lines"][agent_name.as_str()].clone();
    ensure!(back == library(standard, cx)?, "with the settings unset the drawn lines {back} are not the library's");
    // While a turn streams, the lines drawn are the library's for the rows so far, and its work
    // line reads as running.
    type_line(&native, "work slowly 3", cx).await;
    let shape = |v: &Value| v.as_array().map(|a| a.iter().map(|l| (l["item"].clone(), l["rows"].clone())).collect::<Vec<_>>()).unwrap_or_default();
    let (mut streamed, mut running) = (0usize, false);
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        let busy = window.update(cx, |c, _, _| c.transcripts[&agent_name].busy())?;
        let drawn_now = drawn(cx)?;
        if busy {
            let library_now = library(standard, cx)?;
            ensure!(shape(&drawn_now) == shape(&library_now), "while the turn streams the chat draws {drawn_now}, the library {library_now}");
            streamed += 1;
            running |= lines_of(&drawn_now, "work").last().and_then(|l| l["words"].as_str()).is_some_and(|w| !w.is_empty() && !w.starts_with("Worked for ") && !w.starts_with("Stopped after "));
        } else if streamed > 0 {
            break;
        }
    }
    ensure!(streamed > 0 && running, "the work slowly turn: read {streamed} times while it ran, a running work line seen: {running}; lines {}", drawn(cx)?);
    ensure!(drawn(cx)? == library(standard, cx)?, "after the work slowly turn the drawn lines {} are not the library's", drawn(cx)?);
    let report = json!({"streamed": streamed, "lines": first.as_array().map(Vec::len), "work": work, "edits": edits, "closed_h": closed.3, "opened_h": opened.3, "call_h": [call.3, call_open.3], "counts_lines": counted.as_array().map(Vec::len), "each_lines": apart.as_array().map(Vec::len)});
    Ok((Run { connection, layouts, window, native, markers, output }, report))
}

/// Mirror panes (wheel-eg4e.19.1): `wheel pane mirror` puts a mirror of a terminal and of an agent
/// pane in the terminal's space; each draws as its source's kind, attached to the source's terminal
/// or agent, with a header naming `<space> · <pane>`; its header button shows the source, and
/// closing the source closes the mirror.
async fn mirrors(mut run: Run, term_pane: String, agent_pane: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let cli = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?;
        ensure!(out.status.success(), "wheel {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let space = run.window.update(cx, |c, _, _| c.state_json()["panes"][term_pane.as_str()]["space"].as_str().map(str::to_owned))?.ok_or_else(|| anyhow::anyhow!("{term_pane} has no space"))?;
    ensure!(run.window.update(cx, |c, _, _| c.server_has("pane_mirror"))?, "wheeld does not list pane_mirror");
    let term_mirror = cli(&["pane", "mirror", &term_pane, "--space", &space])?;
    let agent_mirror = cli(&["pane", "mirror", &agent_pane, "--space", &space])?;
    let (mut term_state, mut agent_state) = (Value::Null, Value::Null);
    for _ in 0..100 {
        pump(&mut run.connection, 100, &mut run.layouts, run.window, cx).await?;
        draw(run.window, None, cx)?;
        term_state = pane_state(run.window, &term_mirror, cx)?;
        agent_state = pane_state(run.window, &agent_mirror, cx)?;
        if term_state["mirror"]["source"] == term_pane.as_str() && agent_state["mirror"]["source"] == agent_pane.as_str() && term_state["visible"] == true && agent_state["visible"] == true
            && term_state["terminal"]["attached"] == true {
            break;
        }
    }
    let source_term = pane_state(run.window, &term_pane, cx)?["term"].clone();
    let source_agent = pane_state(run.window, &agent_pane, cx)?["agent"].clone();
    ensure!(term_state["mirror"]["source"] == term_pane.as_str() && term_state["kind"] == "terminal" && term_state["term"] == source_term, "the terminal mirror is {term_state}");
    // One terminal model per term: the mirror draws the source's, screen and all.
    let source_screen = pane_state(run.window, &term_pane, cx)?["terminal"].clone();
    ensure!(term_state["terminal"]["term"] == source_term && term_state["terminal"]["attached"] == true && term_state["terminal"]["viewport"] == source_screen["viewport"],
        "the terminal mirror draws {}, not its source's model {source_screen}", term_state["terminal"]);
    ensure!(agent_state["mirror"]["source"] == agent_pane.as_str() && agent_state["kind"] == "agent" && agent_state["agent"] == source_agent, "the agent mirror is {agent_state}");
    let status: Value = serde_json::from_str(&cli(&["status", "--json"])?)?;
    let space_name = status["spaces"].as_array().and_then(|a| a.iter().find(|s| s["id"] == space.as_str())).and_then(|s| s["name"].as_str()).unwrap_or_default().to_owned();
    let title = term_state["mirror"]["title"].as_str().unwrap_or_default().to_owned();
    ensure!(title.starts_with(&format!("{space_name} · ")), "the mirror's header reads {title:?}");
    draw(run.window, Some(run.output.join("client-mirrors.png")), cx)?;
    // The header's button shows the source: a real press on it focuses the source pane.
    press_named(&run.native, run.window, &agent_mirror, "mirror-source", cx).await?;
    let focused = pane_state(run.window, &agent_pane, cx)?["focused"].clone();
    ensure!(focused == true, "pressing the mirror's source button left {agent_pane} unfocused");
    cli(&["pane", "close", &agent_mirror])?;
    cli(&["pane", "close", &term_mirror])?;
    for _ in 0..50 {
        pump(&mut run.connection, 100, &mut run.layouts, run.window, cx).await?;
        if pane_state(run.window, &term_mirror, cx)?.is_null() {
            break;
        }
    }
    draw(run.window, None, cx)?;
    let report = json!({"terminal": {"pane": term_mirror, "source": term_pane, "kind": term_state["kind"], "term": term_state["term"], "model_term": term_state["terminal"]["term"], "title": title, "visible": term_state["visible"]},
        "agent": {"pane": agent_mirror, "source": agent_pane, "kind": agent_state["kind"], "agent": agent_state["agent"], "title": agent_state["mirror"]["title"]},
        "source_button_focused_source": focused, "closed_with_close": pane_state(run.window, &term_mirror, cx)?.is_null()});
    std::fs::write(run.output.join("mirrors-report.json"), serde_json::to_vec_pretty(&report)?)?;
    Ok((run, report))
}

/// The agent pane's pane state as `/state` reports it.
fn pane_state(window: ClientWindow, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    Ok(window.update(cx, |c, _, _| c.state_json()["panes"][pane].clone())?)
}

/// Press a control the last frame drew, by its recorded name, with real mouse events.
async fn press_named(native: &Native, window: ClientWindow, agent: &str, name: &str, cx: &mut AsyncApp) -> Result<()> {
    let b = window.update(cx, |c, _, _| c.control_bounds(agent, name))?.ok_or_else(|| anyhow::anyhow!("{name} was not drawn"))?;
    let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":p}));
    native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    tick(cx, 150).await;
    draw(window, None, cx)
}

/// Pump wheeld's events and draw until `want` holds of the agent pane's `/state`, or fail with `what`.
async fn wait_pane(run: &mut Run, pane: &str, what: &str, want: impl Fn(&Value) -> bool, cx: &mut AsyncApp) -> Result<Value> {
    let mut state = Value::Null;
    for _ in 0..100 {
        pump(&mut run.connection, 100, &mut run.layouts, run.window, cx).await?;
        draw(run.window, None, cx)?;
        state = pane_state(run.window, pane, cx)?;
        if want(&state["footer"]) {
            return Ok(state["footer"].clone());
        }
    }
    let (focus, menus) = run.window.update(cx, |c, _, _| { let s = c.state_json(); (s["focus"].clone(), json!({"palette": s["palette"], "pane_menu": s["pane_menu"]})) })?;
    let shown: Value = state.as_object().map(|o| o.iter().filter(|(k, _)| k.as_str() != "footer").map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    anyhow::bail!("{what}: the pane's footer is {}; the pane is {shown}; focus {focus}; {menus}", state["footer"])
}

/// Send `text` to the agent in `pane` through `wheel agent send`, as a person's script would.
async fn agent_send(pane: &str, text: &str, cx: &mut AsyncApp) -> Result<()> {
    let mut child = std::process::Command::new(std::env::var("WHEEL_CLIENT_CLI")?)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "send", "--timeout", "60", pane, text])
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn()?;
    // Waited for on the executor's timer, so the client keeps reading wheeld while the turn runs.
    for _ in 0..700 {
        if let Some(status) = child.try_wait()? {
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                std::io::Read::read_to_string(&mut e, &mut err)?;
            }
            ensure!(status.success(), "wheel agent send {text:?}: {err}");
            return Ok(());
        }
        tick(cx, 100).await;
    }
    child.kill()?;
    child.wait()?;
    anyhow::bail!("wheel agent send {text:?} did not finish in 70 s")
}

/// The composer's + menu (wheel-e1xk.3, wheel-zxts.14): a press on the + opens its menu (Add
/// files…, then Clear chat where the harness clears) just above the button; the arrow keys move
/// through its rows, Clear chat asks first, and a second press on the + closes it.
fn plus_menu(run: Run, agent_name: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let (window, native) = (run.window, run.native.clone());
    let click = |b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    draw(window, None, cx)?;
    let plus = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "plus"))?.ok_or_else(|| anyhow::anyhow!("{agent_name}'s composer drew no +"))?;
    click(plus);
    draw(window, None, cx)?;
    let open = window.update(cx, |c, _, _| c.open_menu())?;
    ensure!(open == Some((agent_name.clone(), "+".into())), "a press on the + at {plus:?} left the open menu {open:?}");
    let rows: Vec<(String, (f32, f32, f32, f32))> = window.update(cx, |c, _, _| c.controls_drawn(&agent_name))?.into_iter().filter(|(id, _)| id.starts_with("plus:")).collect();
    let ids: Vec<&str> = rows.iter().map(|(id, _)| id.as_str()).collect();
    ensure!(ids == ["plus:add-files", "plus:clear"] || ids == ["plus:add-files"], "the + menu's rows: {ids:?}");
    ensure!(rows.windows(2).all(|w| w[0].1.1 < w[1].1.1) && rows.iter().all(|(_, b)| b.1 + b.3 <= plus.1 + 0.5), "the + menu's rows {rows:?} are not one under the other above the + {plus:?}");
    // Its bottom row sits on the +: it opens from the button, never off to one side.
    ensure!(rows.last().is_some_and(|(_, b)| plus.1 - (b.1 + b.3) < 12. && (b.0 - plus.0).abs() < 12.), "the + menu's last row {:?} is not just above the + {plus:?}", rows.last());
    draw(window, Some(run.output.join("client-plus-menu.png")), cx)?;
    // The keys work it as a config menu: it opens on its first row; Down and Up move.
    let opened_on = window.update(cx, |c, _, _| c.menu_row())?;
    native.call(json!({"op":"post_key","text":"\u{f701}","code":125}));
    draw(window, None, cx)?;
    let after_down = window.update(cx, |c, _, _| c.menu_row())?;
    native.call(json!({"op":"post_key","text":"\u{f700}","code":126}));
    draw(window, None, cx)?;
    let after_up = window.update(cx, |c, _, _| c.menu_row())?;
    ensure!((opened_on, after_down, after_up) == (0, rows.len().min(2) - 1, 0), "the + menu's rows from the keys (opened, Down, Up): {:?}", (opened_on, after_down, after_up));
    // Clear chat asks first; declined, nothing is sent and the conversation stays.
    let mut cleared = Value::Null;
    if let Some((_, clear)) = rows.iter().find(|(id, _)| id == "plus:clear") {
        let rows_before = window.update(cx, |c, _, _| c.transcripts[&agent_name].rows.len())?;
        click(*clear);
        draw(window, None, cx)?;
        let asked = window.update(cx, |c, _, _| c.confirmation.as_ref().map(|c| (c.title.clone(), c.button.clone())))?;
        ensure!(asked == Some(("Clear this chat?".into(), "Clear Chat".into())), "Clear chat asked {asked:?}");
        window.update(cx, |c, _, _| c.answer_confirmation(false))?;
        // A frame without the sheet, so the next press reaches the composer.
        draw(window, None, cx)?;
        let rows_after = window.update(cx, |c, _, _| c.transcripts[&agent_name].rows.len())?;
        ensure!(rows_after == rows_before && window.update(cx, |c, _, _| c.open_menu())?.is_none(), "declining Clear chat changed the transcript ({rows_before} rows, then {rows_after}) or left the menu open");
        cleared = json!({"asked": asked, "declined_rows": [rows_before, rows_after]});
        click(plus);
        draw(window, None, cx)?;
        let reopened = window.update(cx, |c, _, _| (c.open_menu(), c.state_json()["confirmation"].clone(), c.presses.clone()))?;
        ensure!(reopened.0 == Some((agent_name.clone(), "+".into())), "a press on the + after declining Clear chat left the menu {:?} (confirmation {}, presses {:?})", reopened.0, reopened.1, reopened.2);
    }
    // A second press on the + closes the menu.
    click(plus);
    draw(window, None, cx)?;
    ensure!(window.update(cx, |c, _, _| c.open_menu())?.is_none(), "a second press on the + left the menu open");
    Ok((run, json!({"rows": ids, "keys": [opened_on, after_down, after_up], "clear": cleared})))
}

/// Runs `wheel agent steps` for `pane` with `args`.
async fn agent_steps(pane: &str, args: &[&str], cx: &AsyncApp) -> Result<()> {
    let out = {
        let (cli, pane, args) = (std::env::var("WHEEL_CLIENT_CLI")?, pane.to_owned(), args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        cx.background_executor().spawn(async move { std::process::Command::new(cli).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "steps", "--agent", &pane]).args(args).output() }).await?
    };
    ensure!(out.status.success(), "wheel agent steps: {}", String::from_utf8_lossy(&out.stderr));
    Ok(())
}

/// The steps an agent lists (wheel-e916.28): the folded box, every step after a press, the last
/// step alone once all are done, and nothing after the next message.
async fn step_list(mut run: Run, agent_pane: String, agent_name: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let (window, native, output) = (run.window, run.native.clone(), run.output.clone());
    let marks = |f: &Value| f["steps"]["rows"].as_array().map(|r| r.iter().map(|r| format!("{} {} {}", r["text"].as_str().unwrap_or("?"), r["mark"].as_str().unwrap_or("?"), r["drawn"])).collect::<Vec<_>>()).unwrap_or_default();
    agent_steps(&agent_pane, &["--at", "4", "read", "rules", "command", "Mac", "iPhone", "checks"], cx).await?;
    let folded = wait_pane(&mut run, &agent_pane, "the folded steps", |f| f["steps"]["count"] == "3 of 6 done" && f["steps"]["at"].is_array() && marks(f) == ["Mac paused true", "iPhone waiting true"], cx).await?["steps"].clone();
    draw(window, Some(output.join("client-steps.png")), cx)?;
    press_named(&native, window, &agent_name, "steps:line", cx).await?;
    let open = wait_pane(&mut run, &agent_pane, "every step", |f| f["steps"]["open"] == true && marks(f) == ["read done true", "rules done true", "command done true", "Mac paused true", "iPhone waiting true", "checks waiting true"], cx).await?["steps"].clone();
    draw(window, Some(output.join("client-steps-open.png")), cx)?;
    agent_steps(&agent_pane, &["--done"], cx).await?;
    let done = wait_pane(&mut run, &agent_pane, "the finished list folded to its last step", |f| f["steps"]["finished"] == "checks" && f["steps"]["count"] == "6 of 6 done" && f["steps"]["open"] == false && marks(f).is_empty(), cx).await?["steps"].clone();
    draw(window, Some(output.join("client-steps-done.png")), cx)?;
    agent_send(&agent_pane, "hello", cx).await?;
    wait_pane(&mut run, &agent_pane, "the finished list gone with the next message", |f| f["steps"].is_null(), cx).await?;
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&agent_name, "steps:line"))?.is_none(), "the step list is still drawn");
    // The press that opened the last list opens no later one.
    agent_steps(&agent_pane, &["next", "after", "last"], cx).await?;
    wait_pane(&mut run, &agent_pane, "a new list folded", |f| f["steps"]["open"] == false && f["steps"]["count"] == "0 of 3 done" && marks(f).len() == 2, cx).await?;
    agent_steps(&agent_pane, &["--clear"], cx).await?;
    wait_pane(&mut run, &agent_pane, "the cleared list gone", |f| f["steps"].is_null(), cx).await?;
    Ok((run, json!({"folded": folded, "open": open, "done": done})))
}

/// Background tasks (wheel-96jo): the fake agent starts a background shell and a subagent; the
/// strip above the composer has a row for each with its latest line and running time, and the
/// shell's call on the transcript reads `● running m:ss`.
async fn running_strip(run: Run, agent_pane: String, agent_name: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let mut run = run;
    let (window, native, output) = (run.window, run.native.clone(), run.output.clone());
    if window.update(cx, |c, _, _| c.focus.current.clone())?.as_deref() != Some(agent_pane.as_str()) {
        let f = pane_state(window, &agent_pane, cx)?["frame"].clone();
        let p = [f[0].as_f64().unwrap_or(0.) + f[2].as_f64().unwrap_or(0.) / 2., f[1].as_f64().unwrap_or(0.) + f[3].as_f64().unwrap_or(0.) / 2.];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
        tick(cx, 300).await;
    }
    let draft = pane_state(window, &agent_pane, cx)?["draft"].as_str().unwrap_or_default().chars().count();
    erase(&native, draft, cx).await;
    let before = wait_pane(&mut run, &agent_pane, "before any task", |f| f["tasks"].as_array().is_some_and(Vec::is_empty) || f.is_null(), cx).await?;
    agent_send(&agent_pane, "start background", cx).await?;
    let shown = |f: &Value| f["tasks"].as_array().is_some_and(|t| t.len() == 3 && t[1]["latest"] == "2 tool calls \u{b7} last: Bash \u{b7} 26.7k tokens" && t[0]["strip_row_drawn"] == true && t[1]["strip_row_drawn"] == false)
        && f["more"].is_null() && f["subagents"]["drawn"] == "line" && f["subagents"]["count"] == "0 of 2 done" && f["subagents"]["current"] == "review the diff"
        && f["marks"].as_array().is_some_and(|m| m.len() == 2);
    let footer = match wait_pane(&mut run, &agent_pane, "the shell's row and the subagents' line", shown, cx).await {
        Ok(footer) => footer,
        Err(e) => {
            let read = std::process::Command::new(std::env::var("WHEEL_CLIENT_CLI")?)
                .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "read", &agent_pane]).output()?;
            let text = String::from_utf8_lossy(&read.stdout);
            let tail: String = text.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
            anyhow::bail!("{e}; wheeld's transcript ends: {tail}{}", String::from_utf8_lossy(&read.stderr));
        }
    };
    let (shell, sub) = (&footer["tasks"][0], &footer["tasks"][1]);
    ensure!(footer["background_text"] == "1 shell \u{b7} 2 agents", "the status line reads {}", footer["background_text"]);
    ensure!(shell["id"] == "bash-1" && shell["kind"] == "shell" && shell["command"] == "make deploy-client" && shell["call"] == "bg-call-1" && shell["latest"] == "line 3" && shell["output_bytes"] == 32 && shell["percent"] == 42 && shell["progress_bar_drawn"] == true,
        "the shell's strip row: {shell}");
    ensure!(sub["id"] == "agent-1" && sub["kind"] == "agent" && sub["call"] == "bg-call-2", "the subagent: {sub}");
    let clock = |t: &Value| t["elapsed"].as_str().is_some_and(|e| e.split(':').count() == 2 && e.split(':').all(|p| p.chars().all(|c| c.is_ascii_digit())));
    ensure!(clock(shell) && clock(sub), "running times are not m:ss: {} {}", shell["elapsed"], sub["elapsed"]);
    let mark = footer["marks"].as_array().and_then(|m| m.iter().find(|m| m["call"] == "bg-call-1")).cloned().unwrap_or(Value::Null);
    let text = mark["text"].as_str().unwrap_or_default();
    ensure!(text.starts_with("\u{25cf} running ") && clock(&json!({"elapsed": text.trim_start_matches("\u{25cf} running ")})), "the call's transcript row reads {mark}");
    ensure!(footer["ticking"] == true, "no redraw is armed to tick the clocks: {footer}");
    draw(window, Some(output.join("client-running-strip.png")), cx)?;
    press_named(&native, window, &agent_name, "subagents:line", cx).await?;
    let all = wait_pane(&mut run, &agent_pane, "a row for each subagent", |f| f["subagents"]["open"] == true, cx).await?;
    draw(window, Some(output.join("client-running-all.png")), cx)?;
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&agent_name, "subagent:agent-2"))?.is_some(), "the second subagent has no row in the open list");
    agent_send(&agent_pane, "more background", cx).await?;
    let five = wait_pane(&mut run, &agent_pane, "four subagents", |f| f["subagents"]["count"] == "0 of 4 done", cx).await?;
    draw(window, Some(output.join("client-running-five.png")), cx)?;
    agent_send(&agent_pane, "drop background", cx).await?;
    let dropped = wait_pane(&mut run, &agent_pane, "the ended subagents still listed beside the one working",
        |f| f["subagents"]["count"] == "3 of 4 done" && f["subagents"]["current"] == "review the diff" && f["subagents"]["rows"][0]["state"] == "done", cx).await?;
    draw(window, Some(output.join("client-running-dropped.png")), cx)?;
    agent_send(&agent_pane, "restore background", cx).await?;
    wait_pane(&mut run, &agent_pane, "the first subagent working again, listed once", |f| f["subagents"]["count"] == "2 of 4 done", cx).await?;
    press_named(&native, window, &agent_name, "subagents:line", cx).await?;
    wait_pane(&mut run, &agent_pane, "the line alone", |f| f["subagents"]["open"] == false, cx).await?;
    let report = json!({"before": before, "footer": footer, "mark": mark, "all": all, "five": five, "dropped": dropped});
    Ok((run, report))
}

/// Press the pane's zoom button with real mouse events and pump until the grid's motion ends in
/// the wanted state. A pane in the grid is short; the full view needs the room a zoom gives it.
async fn zoom_pane(run: &mut Run, pane: &str, on: bool, cx: &mut AsyncApp) -> Result<()> {
    let button = pane_state(run.window, pane, cx)?["header_buttons"]["zoom"]["frame"].clone();
    let f: Vec<f64> = button.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
    ensure!(f.len() == 4, "the zoom button's frame is {button}");
    let p = [f[0] + f[2] / 2., f[1] + f[3] / 2.];
    run.native.call(json!({"op":"post_mouse","kind":"down","point":p}));
    run.native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    for _ in 0..60 {
        pump(&mut run.connection, 100, &mut run.layouts, run.window, cx).await?;
        draw(run.window, None, cx)?;
        let motion = run.window.update(cx, |c, _, _| c.state_json()["grid_motion"].clone())?;
        if motion["moving"] != true && motion["zoomed"].is_null() != on {
            return Ok(());
        }
    }
    anyhow::bail!("the pane {pane} never {} zoomed", if on { "became" } else { "stopped being" })
}

/// The strip's row opened to its last lines, the full view over the transcript with the text
/// `task_output` returned, its tabs, Escape, Show in Transcript, and the tasks ending.
async fn running_full_view(run: Run, agent_pane: String, agent_name: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let mut run = run;
    let (window, native, output) = (run.window, run.native.clone(), run.output.clone());
    press_named(&native, window, &agent_name, "task-row:bash-1", cx).await?;
    let open = wait_pane(&mut run, &agent_pane, "the shell's row open", |f| f["tasks"][0]["expanded"] == true, cx).await?;
    ensure!(open["tasks"][0]["detail"] == json!(["line 1", "line 2", "line 3"]), "the open row's lines: {}", open["tasks"][0]["detail"]);
    draw(window, Some(output.join("client-running-row-open.png")), cx)?;
    zoom_pane(&mut run, &agent_pane, true, cx).await?;
    press_named(&native, window, &agent_name, "task-full:bash-1", cx).await?;
    let full = wait_pane(&mut run, &agent_pane, "the full view with the shell's output",
        |f| f["full_task"] == "bash-1" && f["full_view_drawn"] == true && f["tasks"][0]["output_read"] == "line 1\nline 2\nline 3\n", cx).await?;
    ensure!(full["tasks"][0]["output_read_bytes"] == 21, "the output read: {}", full["tasks"][0]);
    draw(window, Some(output.join("client-running-full.png")), cx)?;
    press_named(&native, window, &agent_name, "task-tab:agent-1", cx).await?;
    wait_pane(&mut run, &agent_pane, "the subagent's tab", |f| f["full_task"] == "agent-1", cx).await?;
    press_named(&native, window, &agent_name, "task-tab:bash-1", cx).await?;
    wait_pane(&mut run, &agent_pane, "the shell's tab", |f| f["full_task"] == "bash-1", cx).await?;
    native.call(json!({"op":"post_key","text":"\u{1b}","code":53}));
    let escaped = wait_pane(&mut run, &agent_pane, "Escape closing the full view", |f| f["full_task"].is_null(), cx).await?;
    press_named(&native, window, &agent_name, "task-full:bash-1", cx).await?;
    wait_pane(&mut run, &agent_pane, "the full view again", |f| f["full_task"] == "bash-1" && f["full_view_drawn"] == true, cx).await?;
    press_named(&native, window, &agent_name, "task-reveal:bash-1", cx).await?;
    wait_pane(&mut run, &agent_pane, "Show in Transcript closing the full view", |f| f["full_task"].is_null(), cx).await?;
    let revealed = window.update(cx, |c, _, _| c.toast_log.iter().any(|l| l.contains("shows call bg-call-1")))?;
    ensure!(revealed, "the log does not say the transcript scrolled to bg-call-1");
    agent_send(&agent_pane, "end background", cx).await?;
    let ended = wait_pane(&mut run, &agent_pane, "the tasks ending",
        |f| f["tasks"].as_array().is_some_and(Vec::is_empty) && f["background_text"].is_null() && f["marks"].as_array().is_some_and(Vec::is_empty)
            && f["subagents"]["count"] == "4 of 4 done" && f["subagents"]["state"] == "done" && f["subagents"]["drawn"] != "none", cx).await?;
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&agent_name, "task-row:bash-1"))?.is_none(), "a strip row is still drawn after the tasks ended");
    draw(window, Some(output.join("client-running-ended.png")), cx)?;
    zoom_pane(&mut run, &agent_pane, false, cx).await?;
    Ok((run, json!({"open": open, "full": full, "escaped": escaped["full_task"], "revealed": revealed, "ended": ended})))
}

/// A dynamic workflow (`local_workflow`, no output file): its strip row reads its agents finished,
/// the one running and its tokens, never "no output yet", and draws a progress bar; its open row
/// lists each agent with its state.
async fn running_workflow(run: Run, agent_pane: String, agent_name: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let mut run = run;
    let (window, native, output) = (run.window, run.native.clone(), run.output.clone());
    agent_send(&agent_pane, "start workflow", cx).await?;
    let shown = |f: &Value| f["tasks"].as_array().is_some_and(|t| t.len() == 1 && t[0]["progress_bar_drawn"] == true) && f["subagents"].is_null();
    let footer = wait_pane(&mut run, &agent_pane, "the workflow's row with its progress bar, and the finished subagents gone with the new message", shown, cx).await?;
    let wf = &footer["tasks"][0];
    ensure!(wf["kind"] == "agent" && wf["latest"] == "2/4 agents \u{b7} Review: bugs \u{b7} 350.7k tokens" && wf["progress"] == json!({"done": 2, "total": 4}),
        "the workflow's strip row: {wf}");
    draw(window, Some(output.join("client-running-workflow.png")), cx)?;
    press_named(&native, window, &agent_name, "task-row:wf-1", cx).await?;
    let open = wait_pane(&mut run, &agent_pane, "the workflow's row open", |f| f["tasks"][0]["expanded"] == true, cx).await?;
    // The running agent's time moves, so its line is matched up to the minute.
    let lines: Vec<&str> = open["tasks"][0]["detail"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    ensure!(matches!(lines[..], [a, b, c, d, e] if a == "\u{25cf} Review  2 of 3" && b == "   \u{2713} tracking \u{b7} sonnet \u{b7} 2:10" && c == "   \u{2713} docs \u{b7} sonnet \u{b7} 1:05"
        && d.starts_with("   \u{25cf} bugs \u{b7} opus \u{b7} 1:") && e == "\u{25cb} Land    not started"), "the open row's lines: {lines:?}");
    draw(window, Some(output.join("client-running-workflow-open.png")), cx)?;
    agent_send(&agent_pane, "end background", cx).await?;
    wait_pane(&mut run, &agent_pane, "the workflow ending", |f| f["tasks"].as_array().is_some_and(Vec::is_empty), cx).await?;
    Ok((run, json!({"row": wf, "open": open["tasks"][0]["detail"]})))
}

/// A Markdown reply drawn as blocks, its first line selected with the pointer and copied.
async fn markdown_reply(mut run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    // Zoomed, so the reply's first line shows above the composer's two rows.
    set_zoom(&mut run, &agent_pane, true, cx).await?;
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    // Markdown: a message sent through the CLI comes back echoed as the reply, so its fenced
    // block is drawn as a code block with its language label and syntax colours; the first line
    // of that reply is selected with the pointer and copied with Command-C.
    // A long paragraph and a long list item follow it: each wraps inside the pane, in the echoed
    // person's message as in the reply.
    let long = "Bazzite's two entries got IDs 3289286809 and 4100235141, the ones the art was filed under, and the Deck's match too. ".repeat(3);
    let markdown_message = format!("Here is code:\n\n```rust\nfn main() {{ println!(\"hi\"); }}\n```\n\n{long}\n\n- {long}");
    let markdown_message = markdown_message.as_str();
    let sent = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "send", &agent_pane, markdown_message, "--timeout", "30"])
        .output()?;
    ensure!(sent.status.success(), "agent send failed: {}{}", String::from_utf8_lossy(&sent.stdout), String::from_utf8_lossy(&sent.stderr));
    let mut md_row = None;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let (state, rows) = rows(cx)?;
        md_row = rows.iter().position(|r| matches!(&r.kind, Kind::Reply(t) if t.contains("```rust") && t.contains("println")));
        if md_row.is_some() && state == "ready" && rows.iter().all(|r| !r.open) {
            break;
        }
    }
    let rows_now = rows(cx)?.1;
    let md_row = md_row.ok_or_else(|| anyhow::anyhow!("no Markdown reply arrived: {rows_now:?}"))?;
    window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, md_row);
        cx.notify();
    })?;
    draw(window, None, cx)?;
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-markdown.png")), cx)?;
    let drawn = window.update(cx, |c, _, _| c.drawn_texts(&agent_name))?;
    let code_blocks: Vec<&Drawn> = drawn.iter().filter(|d| d.kind == "code").collect();
    ensure!(code_blocks.len() == 1 && code_blocks[0].language.as_deref() == Some("rust") && code_blocks[0].highlighted,
        "code blocks drawn: {:?}; every text drawn for row {md_row}: {:?}", code_blocks.iter().map(|d| (d.language.clone(), d.highlighted, d.text.clone())).collect::<Vec<_>>(),
        drawn.iter().map(|d| (d.kind, d.row, d.block, d.text.chars().take(24).collect::<String>())).collect::<Vec<_>>());
    // The reply's long paragraph and list item, and the echoed message when it is on screen, end
    // inside the pane and wrap onto more than one line.
    let pane_frame = window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()]["frame"].clone())?;
    let pane_right = pane_frame[0].as_f64().unwrap_or(0.) + pane_frame[2].as_f64().unwrap_or(0.);
    let wraps: Vec<Value> = drawn.iter().filter(|d| d.text.contains("Bazzite")).map(|d| {
        let b = d.layout.bounds();
        let lines = (f32::from(b.size.height) / f32::from(d.layout.line_height())).round();
        json!({"row": d.row, "kind": d.kind, "right": f32::from(b.origin.x + b.size.width), "lines": lines})
    }).collect();
    ensure!(wraps.iter().filter(|w| w["row"] == json!(md_row)).count() == 2 && wraps.iter().all(|w| w["right"].as_f64().unwrap_or(f64::MAX) <= pane_right + 0.5 && w["lines"].as_f64().unwrap_or(0.) > 1.),
        "long texts must wrap inside the pane (right edge {pane_right}): {wraps:?}");
    let para = drawn.iter().find(|d| d.row == md_row && d.kind == "reply").ok_or_else(|| anyhow::anyhow!("the Markdown reply drew no paragraph"))?;
    let first_line_len = para.text.find('\n').unwrap_or(para.text.len());
    let (from, to) = window.update(cx, |c, _, _| (c.text_point(&agent_name, md_row, para.block, 0), c.text_point(&agent_name, md_row, para.block, first_line_len)))?;
    let from = from.ok_or_else(|| anyhow::anyhow!("no point for the line start"))?;
    let to = to.ok_or_else(|| anyhow::anyhow!("no point for the line end"))?;
    let (from, to) = ([f64::from(from.0) - 1., f64::from(from.1)], [f64::from(to.0) + 1., f64::from(to.1)]);
    native.call(json!({"op":"post_mouse","kind":"down","point":from}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[(from[0] + to[0]) / 2., from[1]]}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":to}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"up","point":to}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-selection.png")), cx)?;
    let selected = window.update(cx, |c, _, _| c.selected_text())?;
    let expected_line = para.text.lines().next().unwrap_or("").to_owned();
    ensure!(selected.as_deref() == Some(expected_line.as_str()), "selected {selected:?}, wanted {expected_line:?} (dragged {from:?} to {to:?}; {})", window.update(cx, |c, _, _| c.selection_debug(&agent_name))?);
    native.call(json!({"op":"post_key","text":"c","code":8,"command":true}));
    tick(cx, 300).await;
    let clipboard = cx.update(|app| app.read_from_clipboard().and_then(|i| i.text()));
    ensure!(clipboard.as_deref() == Some(expected_line.as_str()), "clipboard after Command-C: {clipboard:?}");
    let markdown_report = json!({"code_blocks": code_blocks.len(), "highlighted": code_blocks[0].highlighted, "language": code_blocks[0].language.clone(), "selected_text": selected, "clipboard": clipboard,
        "reply_row": md_row, "wraps": wraps, "pane_right": pane_right, "blocks": drawn.iter().filter(|d| d.row == md_row).map(|d| json!({"kind": d.kind, "text": d.text.clone()})).collect::<Vec<Value>>()});
    let mut run = Run { connection, layouts, window, native, markers, output };
    set_zoom(&mut run, &agent_pane, false, cx).await?;
    Ok((run, markdown_report))
}

/// Inline images (wheel-eg4e.19.5): an echoed reply holding a Markdown image of a PNG on disk
/// and one of a file that is not there draws the PNG between its paragraphs at its own size, the
/// missing one as a line saying why, and `/state`'s `chat_images` lists both.
async fn inline_image(run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    // Zoomed, so the reply and its picture are on screen for the picture the step takes.
    let mut run = run;
    set_zoom(&mut run, &agent_pane, true, cx).await?;
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let png = output.join("inline-image.png");
    image::RgbaImage::from_fn(160, 90, |x, y| image::Rgba([(x * 255 / 160) as u8, (y * 255 / 90) as u8, 160, 255])).save(&png)?;
    let missing = output.join("no-such-image.png");
    // A run before this one wrote it (the step below does).
    let _ = std::fs::remove_file(&missing);
    let message = format!("The chart:\n\n![a gradient]({})\n\nAnd one that is gone: ![gone]({})", png.display(), missing.display());
    let sent = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "send", &agent_pane, &message, "--timeout", "30"])
        .output()?;
    ensure!(sent.status.success(), "agent send failed: {}{}", String::from_utf8_lossy(&sent.stdout), String::from_utf8_lossy(&sent.stderr));
    let source = png.to_string_lossy().into_owned();
    let mut row = None;
    let mut listed = Value::Null;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if row.is_none() {
            row = window.update(cx, |c, _, _| c.transcripts.get(&agent_name).and_then(|t| t.rows.iter().position(|r| matches!(&r.kind, Kind::Reply(t) if t.contains("a gradient")))))?;
            if let Some(r) = row {
                window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, r);
        cx.notify();
    })?;
            }
        }
        draw(window, None, cx)?;
        listed = window.update(cx, |c, _, _| c.state_json()["chat_images"][agent_name.as_str()].clone())?;
        let done = listed.as_array().is_some_and(|l| l.len() == 2 && l.iter().all(|i| i["loaded"] == true || !i["error"].is_null()));
        if done {
            break;
        }
    }
    let row = row.ok_or_else(|| anyhow::anyhow!("no reply with the image arrived"))?;
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-inline-image.png")), cx)?;
    let list = listed.as_array().cloned().unwrap_or_default();
    let shown = list.iter().find(|i| i["source"] == json!(source)).ok_or_else(|| anyhow::anyhow!("/state chat_images does not list {source}: {listed}"))?;
    ensure!(shown["row"] == json!(row) && shown["loaded"] == true && shown["width"] == 160 && shown["height"] == 90 && shown["drawn"] == json!([160., 90.]) && shown["bytes"].as_u64().unwrap_or(0) > 0,
        "the PNG should load at 160x90 in row {row}: {shown}");
    let gone = list.iter().find(|i| i["source"] == json!(missing.to_string_lossy())).ok_or_else(|| anyhow::anyhow!("/state chat_images does not list the missing image: {listed}"))?;
    ensure!(gone["loaded"] == false && gone["error"].as_str().is_some_and(|e| !e.is_empty()), "the missing image should say why: {gone}");
    // The image splits the reply: its paragraphs are drawn as texts, the alt text is not.
    let drawn = window.update(cx, |c, _, _| c.drawn_texts(&agent_name))?;
    let texts: Vec<String> = drawn.iter().filter(|d| d.row == row).map(|d| d.text.to_string()).collect();
    ensure!(texts.iter().any(|t| t.ends_with("The chart:")) && texts.iter().all(|t| !t.contains("a gradient")), "the reply's texts: {texts:?}");
    // wheel-eg4e.19.13: the missing file is written and the PNG rewritten at another size; a new
    // row asks again, and both draw what is on disk now.
    image::RgbaImage::from_fn(40, 30, |_, _| image::Rgba([200, 60, 60, 255])).save(&missing)?;
    image::RgbaImage::from_fn(120, 60, |x, _| image::Rgba([60, (x * 2) as u8, 200, 255])).save(&png)?;
    let sent = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "send", &agent_pane, "Both are on disk now.", "--timeout", "30"])
        .output()?;
    ensure!(sent.status.success(), "agent send failed: {}{}", String::from_utf8_lossy(&sent.stdout), String::from_utf8_lossy(&sent.stderr));
    let size = |l: &Value, src: &str| l.as_array().and_then(|l| l.iter().find(|i| i["source"] == json!(src)).map(|i| (i["loaded"].clone(), i["width"].clone(), i["height"].clone())));
    let gone_src = missing.to_string_lossy().into_owned();
    let mut again = Value::Null;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, row);
        cx.notify();
    })?;
        draw(window, None, cx)?;
        again = window.update(cx, |c, _, _| c.state_json()["chat_images"][agent_name.as_str()].clone())?;
        if size(&again, &source) == Some((json!(true), json!(120), json!(60))) && size(&again, &gone_src) == Some((json!(true), json!(40), json!(30))) {
            break;
        }
    }
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-inline-image-again.png")), cx)?;
    ensure!(size(&again, &source) == Some((json!(true), json!(120), json!(60))), "the rewritten PNG should load again at 120x60: {again}");
    ensure!(size(&again, &gone_src) == Some((json!(true), json!(40), json!(30))), "the image written after its reply should load at 40x30: {again}");
    let report = json!({"row": row, "images": listed, "texts": texts, "after_rewrite": again});
    let mut run = Run { connection, layouts, window, native, markers, output };
    set_zoom(&mut run, &agent_pane, false, cx).await?;
    Ok((run, report))
}

/// The reply the Mermaid step sends: a flowchart that draws and a block that does not parse.
const MERMAID_REPLY: &str = "The plan:\n\n```mermaid\nflowchart LR\n  A[Plan] --> B{Green?}\n  B -->|yes| C[Land]\n  B -->|no| A\n```\n\nAnd a broken one:\n\n```mermaid\nflowchart LR\n  A --> \n  ((((\n```\n";

/// Mermaid diagrams (wheel-eg4e.19.11): an echoed reply holding a flowchart block and one that
/// does not parse draws the flowchart as a picture and the other as its source with the error under
/// it.
async fn mermaid_reply(run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let cli = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?;
        ensure!(out.status.success(), "wheel {args:?}: {}", String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr));
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    // Sends the reply to `pane`'s agent `agent`, zoomed, and waits for its two blocks to draw.
    async fn shown(mut run: Run, pane: &str, agent: &str, shot: &str, cli: &dyn Fn(&[&str]) -> Result<String>, cx: &mut AsyncApp) -> Result<(Run, Value)> {
        set_zoom(&mut run, pane, true, cx).await?;
        cli(&["agent", "send", pane, MERMAID_REPLY, "--timeout", "30"])?;
        let window = run.window;
        let mut row = None;
        let mut listed = Value::Null;
        for _ in 0..200 {
            pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
            if row.is_none() {
                row = window.update(cx, |c, _, _| c.transcripts.get(agent).and_then(|t| t.rows.iter().rposition(|r| matches!(&r.kind, Kind::Reply(t) if t.contains("And a broken one")))))?;
                if let Some(r) = row {
                    window.update(cx, |c, _, cx| {
        c.reveal(agent, r);
        cx.notify();
    })?;
                }
            }
            draw(window, None, cx)?;
            listed = window.update(cx, |c, _, _| c.state_json()["chat_diagrams"][agent].clone())?;
            if let Some(r) = row && listed.as_array().is_some_and(|l| l.iter().filter(|d| d["row"] == json!(r)).count() == 2) {
                break;
            }
        }
        let row = row.ok_or_else(|| anyhow::anyhow!("no reply with the diagrams reached {agent}"))?;
        draw(window, None, cx)?;
        draw(window, Some(run.output.join(shot)), cx)?;
        let list: Vec<Value> = listed.as_array().cloned().unwrap_or_default().into_iter().filter(|d| d["row"] == json!(row)).collect();
        let drawn = list.iter().find(|d| d["drawn"] == true).ok_or_else(|| anyhow::anyhow!("no diagram drew in row {row}: {listed}"))?;
        ensure!(drawn["width"].as_f64().unwrap_or(0.) > 100. && drawn["height"].as_f64().unwrap_or(0.) > 20., "the flowchart's size: {drawn}");
        let failed = list.iter().find(|d| d["drawn"] == false).ok_or_else(|| anyhow::anyhow!("the broken block was not listed: {listed}"))?;
        ensure!(failed["error"].as_str().is_some_and(|e| !e.is_empty()), "the broken block should say why: {failed}");
        // The broken block's source and its error are drawn as texts; the flowchart's source is not.
        let texts: Vec<String> = window.update(cx, |c, _, _| c.drawn_texts(agent))?.into_iter().filter(|d| d.row == row).map(|d| d.text.to_string()).collect();
        ensure!(texts.iter().any(|t| t.contains("((((")) && texts.iter().all(|t| !t.contains("B -->|yes| C[Land]")), "the reply's texts: {texts:?}");
        set_zoom(&mut run, pane, false, cx).await?;
        Ok((run, json!({"pane": pane, "agent": agent, "row": row, "diagrams": list, "texts": texts})))
    }
    let (run, ordinary) = shown(run, &agent_pane, &agent_name, "client-mermaid.png", &cli, cx).await?;
    Ok((run, json!({"agent_pane": ordinary})))
}

/// The reply the chart step sends: a bar chart with two series and a block with a mark no chart has.
const CHART_REPLY: &str = "Builds this week:\n\n```chart\n{\"mark\": \"bar\", \"data\": {\"values\": [{\"x\": \"Mon\", \"y\": 3, \"series\": \"green\"}, {\"x\": \"Mon\", \"y\": 1, \"series\": \"red\"}, {\"x\": \"Tue\", \"y\": 5, \"series\": \"green\"}, {\"x\": \"Wed\", \"y\": 2, \"series\": \"green\"}, {\"x\": \"Wed\", \"y\": 2, \"series\": \"red\"}]}, \"encoding\": {\"x\": {\"field\": \"x\"}, \"y\": {\"field\": \"y\", \"type\": \"quantitative\"}, \"color\": {\"field\": \"series\"}}}\n```\n\nAnd a pie:\n\n```chart\n{\"mark\": \"geoshape\", \"data\": {\"values\": [{}]}}\n```\n";

/// Charts from data (wheel-eg4e.19.12): an echoed reply holding a bar chart block and one whose mark
/// is not a chart's draws the first as a stacked bar chart and the second as its source with the
/// reason under it.
async fn chart_reply(mut run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    set_zoom(&mut run, &agent_pane, true, cx).await?;
    let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(["agent", "send", &agent_pane, CHART_REPLY, "--timeout", "30"]).output()?;
    ensure!(out.status.success(), "wheel agent send: {}", String::from_utf8_lossy(&out.stderr));
    let window = run.window;
    let agent = agent_name.as_str();
    let mut row = None;
    let mut listed = Value::Null;
    for _ in 0..200 {
        pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
        if row.is_none() {
            row = window.update(cx, |c, _, _| c.transcripts.get(agent).and_then(|t| t.rows.iter().rposition(|r| matches!(&r.kind, Kind::Reply(t) if t.contains("And a pie")))))?;
            if let Some(r) = row {
                window.update(cx, |c, _, cx| {
        c.reveal(agent, r);
        cx.notify();
    })?;
            }
        }
        draw(window, None, cx)?;
        listed = window.update(cx, |c, _, _| c.state_json()["chat_charts"][agent].clone())?;
        if let Some(r) = row && listed.as_array().is_some_and(|l| l.iter().filter(|d| d["row"] == json!(r)).count() == 2) {
            break;
        }
    }
    let row = row.ok_or_else(|| anyhow::anyhow!("no reply with the charts reached {agent}"))?;
    draw(window, None, cx)?;
    draw(window, Some(run.output.join("client-chart.png")), cx)?;
    let list: Vec<Value> = listed.as_array().cloned().unwrap_or_default().into_iter().filter(|d| d["row"] == json!(row)).collect();
    let drawn = list.iter().find(|d| d["drawn"] == true).ok_or_else(|| anyhow::anyhow!("no chart drew in row {row}: {listed}"))?;
    ensure!(drawn["mark"] == "bar" && drawn["rows"] == 5 && drawn["series"] == json!(["green", "red"]) && drawn["x"] == json!(["Mon", "Tue", "Wed"]), "the bar chart: {drawn}");
    ensure!(drawn["height"].as_f64().unwrap_or(0.) > 100., "the bar chart's height: {drawn}");
    let failed = list.iter().find(|d| d["drawn"] == false).ok_or_else(|| anyhow::anyhow!("the pie block was not listed: {listed}"))?;
    ensure!(failed["error"] == "mark \"geoshape\" is not drawn", "the second block should say why: {failed}");
    // The pie block's source is drawn as text (its reason line, under it, is in client-chart.png); the bar chart's source is not.
    let texts: Vec<String> = window.update(cx, |c, _, _| c.drawn_texts(agent))?.into_iter().filter(|d| d.row == row).map(|d| d.text.to_string()).collect();
    ensure!(texts.iter().any(|t| t.contains("\"geoshape\"")) && texts.iter().all(|t| !t.contains("\"Tue\"")), "the reply's texts: {texts:?}");
    set_zoom(&mut run, &agent_pane, false, cx).await?;
    Ok((run, json!({"row": row, "charts": list, "texts": texts})))
}

/// Links in the transcript (wheel-6czg): an echoed reply naming a web page, a file that exists,
/// one that does not and a terminal pane draws the three that exist as links (the file as its
/// name, the pane as its chip). A click on the pane link focuses that pane, a click on the page
/// opens a browser pane beside the chat, a Command-click on it goes to the system (recorded, not
/// opened, in the hidden app), and a click on the file opens it in a Files pane beside the chat, at its line.
/// Zoom `pane` in or out through the client, when it is not that way already, and wait for the
/// grid's motion to end. The links step needs the room; it does not test the zoom button.
/// Pump and draw until the grid's zoom has settled `on` (a pane zoomed) or off.
async fn settle_zoom(on: bool, connection: &mut Connection, layouts: &mut usize, window: ClientWindow, cx: &mut AsyncApp) -> Result<()> {
    for _ in 0..60 {
        pump(connection, 100, layouts, window, cx).await?;
        draw(window, None, cx)?;
        let motion = window.update(cx, |c, _, _| c.state_json()["grid_motion"].clone())?;
        if motion["moving"] != true && motion["zoomed"].is_null() != on {
            return Ok(());
        }
    }
    anyhow::bail!("the pane never {} zoomed", if on { "became" } else { "stopped being" })
}

async fn set_zoom(run: &mut Run, pane: &str, on: bool, cx: &mut AsyncApp) -> Result<()> {
    let zoomed = |run: &Run, cx: &mut AsyncApp| run.window.update(cx, |c, _, _| c.state_json()["grid_motion"].clone());
    if zoomed(run, cx)?["zoomed"].is_null() == on {
        run.window.update(cx, |c, _, _| c.toggle_zoom(pane))?;
    }
    for _ in 0..60 {
        pump(&mut run.connection, 100, &mut run.layouts, run.window, cx).await?;
        draw(run.window, None, cx)?;
        let motion = zoomed(run, cx)?;
        if motion["moving"] != true && motion["zoomed"].is_null() != on {
            return Ok(());
        }
    }
    anyhow::bail!("the pane {pane} never {} zoomed: {}", if on { "became" } else { "stopped being" }, zoomed(run, cx)?)
}

async fn chat_links(run: Run, agent_pane: String, agent_name: String, cli_path: String, term_pane: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    let mut run = run;
    let (window, native, output) = (run.window, run.native.clone(), run.output.clone());
    // The grid as the step found it, which it gives back to the steps after it.
    let focus_before = window.update(cx, |c, _, _| c.focus.current.clone())?;
    let splits_before = window.update(cx, |c, _, _| c.splits_to(&agent_pane).into_iter().map(|s| format!("{}:{}:{}:{:.3}", s.id, if s.horizontal { "h" } else { "v" }, if s.first { "first" } else { "second" }, s.ratio)).collect::<Vec<_>>())?;
    // Taken once the grid has stopped moving, so a ratio the step before set has finished drawing.
    let mut frames_before = window.update(cx, |c, _, _| c.state_json()["panes"].as_object().map(|m| m.iter().map(|(id, p)| (id.clone(), p["frame"].clone())).collect::<Vec<_>>()).unwrap_or_default())?;
    for _ in 0..50 {
        pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
        draw(window, None, cx)?;
        let now = window.update(cx, |c, _, _| c.state_json()["panes"].as_object().map(|m| m.iter().map(|(id, p)| (id.clone(), p["frame"].clone())).collect::<Vec<_>>()).unwrap_or_default())?;
        let moving = window.update(cx, |c, _, _| c.state_json()["grid_motion"]["moving"] == true)?;
        let settled = !moving && now == frames_before;
        frames_before = now;
        if settled {
            break;
        }
    }
    // A pane in the grid is short: zoomed, the reply's lines all sit inside the transcript.
    set_zoom(&mut run, &agent_pane, true, cx).await?;
    let fixture = output.join("links-fixture.rs");
    std::fs::write(&fixture, "fn main() {}\nfn two() {}\n")?;
    let fixture = fixture.to_string_lossy().into_owned();
    let message = format!("Links: https://example.com/wheel-links, file {fixture}:2, gone /nowhere/missing-file.rs, pane {term_pane}.");
    let sent = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "send", &agent_pane, &message, "--timeout", "30"])
        .output()?;
    ensure!(sent.status.success(), "agent send failed: {}{}", String::from_utf8_lossy(&sent.stdout), String::from_utf8_lossy(&sent.stderr));
    let reply_row = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).and_then(|t| t.rows.iter().position(|r| matches!(&r.kind, Kind::Reply(t) if t.contains("wheel-links")))));
    let mut links: Vec<(String, String)> = vec![];
    let mut row = None;
    for _ in 0..200 {
        pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
        row = reply_row(cx)?;
        if let Some(r) = row {
            window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, r);
        cx.notify();
    })?;
            draw(window, None, cx)?;
            let drawn = window.update(cx, |c, _, _| c.drawn_texts(&agent_name))?;
            links = drawn.iter().filter(|d| d.row == r && d.kind == "reply").flat_map(|d| d.links.iter().map(|(range, a)| (d.text[range.clone()].to_owned(), a.clone()))).collect();
            if links.len() >= 3 {
                break;
            }
        }
    }
    let row = row.ok_or_else(|| anyhow::anyhow!("no reply naming the links arrived"))?;
    draw(window, Some(output.join("client-links.png")), cx)?;
    let labels: Vec<&str> = links.iter().map(|(l, _)| l.as_str()).collect();
    ensure!(labels.len() == 3 && labels[0] == "https://example.com/wheel-links" && labels[1] == "links-fixture.rs:2" && labels[2].starts_with(&format!("{term_pane} · ")),
        "reply links drawn: {links:?}");
    // Press and release on a link's first word, as the pointer does, with Command or not: its middle may be where the line wraps.
    async fn click(window: ClientWindow, native: &Native, agent: &str, row: usize, label: &str, command: bool, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<Value> {
        let drawn = window.update(cx, |c, _, _| c.drawn_texts(agent))?;
        let d = drawn.iter().find(|d| d.row == row && d.links.iter().any(|(r, _)| &d.text[r.clone()] == label)).ok_or_else(|| anyhow::anyhow!("no link {label}"))?;
        let (r, _) = d.links.iter().find(|(r, _)| &d.text[r.clone()] == label).unwrap();
        let mid = r.start + 1;
        let at = window.update(cx, |c, _, _| c.text_point(agent, d.row, d.block, mid))?.ok_or_else(|| anyhow::anyhow!("no point for {label}"))?;
        window.update(cx, |c, _, _| c.links.last = None)?;
        let point = [f64::from(at.0) + 2., f64::from(at.1)];
        native.call(json!({"op":"post_mouse","kind":"down","point":point,"command":command}));
        tick(cx, 100).await;
        draw(window, None, cx)?;
        native.call(json!({"op":"post_mouse","kind":"up","point":point,"command":command}));
        for _ in 0..30 {
            tick(cx, 50).await;
            draw(window, None, cx)?;
            pump(connection, 50, layouts, window, cx).await?;
            if let Some(last) = window.update(cx, |c, _, _| c.links.last.clone())? {
                return Ok(last);
            }
        }
        anyhow::bail!("a click on {label} did nothing")
    }
    let panes_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.state_json()["panes"].as_object().map(|m| m.iter().map(|(id, p)| (id.clone(), p["kind"].as_str().unwrap_or("").to_owned(), p["url"].as_str().map(str::to_owned))).collect::<Vec<_>>()).unwrap_or_default());
    // A drag from the page link to the pane link selects the text between them and opens nothing.
    let point_of = |cx: &mut AsyncApp, label: &str| -> Result<[f64; 2]> {
        let drawn = window.update(cx, |c, _, _| c.drawn_texts(&agent_name))?;
        let d = drawn.iter().find(|d| d.row == row && d.links.iter().any(|(r, _)| &d.text[r.clone()] == label)).ok_or_else(|| anyhow::anyhow!("no link {label}"))?;
        let (r, _) = d.links.iter().find(|(r, _)| &d.text[r.clone()] == label).unwrap();
        let at = window.update(cx, |c, _, _| c.text_point(&agent_name, d.row, d.block, r.start + 1))?.ok_or_else(|| anyhow::anyhow!("no point for {label}"))?;
        Ok([f64::from(at.0) + 2., f64::from(at.1)])
    };
    let (from, to) = (point_of(cx, labels[0])?, point_of(cx, labels[2])?);
    window.update(cx, |c, _, _| c.links.last = None)?;
    native.call(json!({"op":"post_mouse","kind":"down","point":from}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[(from[0] + to[0]) / 2., (from[1] + to[1]) / 2.]}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":to}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"up","point":to}));
    for _ in 0..6 {
        tick(cx, 50).await;
        draw(window, None, cx)?;
    }
    let (dragged_last, dragged_selection) = window.update(cx, |c, _, _| (c.links.last.clone(), c.selected_text()))?;
    ensure!(dragged_last.is_none() && dragged_selection.as_deref().is_some_and(|t| t.contains("links-fixture.rs")),
        "a drag across links opened {dragged_last:?} and selected {dragged_selection:?} (dragged {from:?} to {to:?}; {})", window.update(cx, |c, _, _| c.selection_debug(&agent_name))?);
    window.update(cx, |c, _, _| c.selection = None)?;
    let link_menu_report = link_menu(&mut run, &agent_pane, &agent_name, row, [labels[0].to_owned(), labels[1].to_owned()], &fixture, cx).await?;
    // The Command-click goes to the system; the hidden app records it and opens nothing.
    let system_click = click(window, &native, &agent_name, row, labels[0], true, &mut run.connection, &mut run.layouts, cx).await?;
    ensure!(system_click["opened"] == "system" && system_click["url"] == "https://example.com/wheel-links" && system_click["skipped"] == true, "Command-click on the page: {system_click}");
    let file_system_click = click(window, &native, &agent_name, row, labels[1], true, &mut run.connection, &mut run.layouts, cx).await?;
    ensure!(file_system_click["opened"] == "system" && file_system_click["url"] == format!("file://{fixture}").as_str() && file_system_click["skipped"] == true, "Command-click on the file: {file_system_click}");
    let mut opened = vec![];
    // Each link opens a pane beside the chat; a second click on the file finds its Files pane there.
    for label in [labels[0], labels[1]] {
        let file = label == labels[1];
        let before: Vec<String> = panes_now(cx)?.into_iter().map(|p| p.0).collect();
        let pressed = click(window, &native, &agent_name, row, label, false, &mut run.connection, &mut run.layouts, cx).await?;
        let want = if file {
            pressed["opened"] == "files" && pressed["path"] == fixture.as_str() && pressed["line"] == 2
        } else {
            pressed["opened"] == "pane" && pressed["url"] == "https://example.com/wheel-links"
        };
        ensure!(want && pressed["beside"] == agent_pane.as_str(), "click on {label}: {pressed}");
        let mut new = None;
        for _ in 0..100 {
            pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
            new = panes_now(cx)?.into_iter().find(|p| !before.contains(&p.0));
            if new.is_some() {
                break;
            }
        }
        let new = new.ok_or_else(|| anyhow::anyhow!("a click on {label} opened no pane"))?;
        ensure!(new.1 == if file { "files" } else { "browser" }, "the pane {label} opened: {new:?}");
        if file {
            let mut shown = Value::Null;
            for _ in 0..100 {
                pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
                draw(window, None, cx)?;
                shown = window.update(cx, |c, _, _| c.state_json()["panes"][new.0.as_str()]["files"]["open"].clone())?;
                if shown["cursor_line"] == 2 {
                    break;
                }
            }
            ensure!(shown["shows"] == "text" && shown["cursor_line"] == 2 && shown["editor_focused"] == false, "the linked file: {shown}");
            // The chat was zoomed: the new pane is seen only once the grid is back.
            settle_zoom(false, &mut run.connection, &mut run.layouts, window, cx).await?;
            draw(window, Some(output.join("client-link-files.png")), cx)?;
            set_zoom(&mut run, &agent_pane, true, cx).await?;
            window.update(cx, |c, _, cx| {
                c.reveal(&agent_name, row);
                cx.notify();
            })?;
            draw(window, None, cx)?;
            let count = panes_now(cx)?.len();
            click(window, &native, &agent_name, row, label, false, &mut run.connection, &mut run.layouts, cx).await?;
            for _ in 0..15 {
                pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
            }
            ensure!(panes_now(cx)?.len() == count, "a second click on {label} added a pane: {:?}", panes_now(cx)?);
        }
        opened.push(json!({"label": label, "pane": new.0, "kind": new.1, "url": new.2, "click": pressed}));
        let id = new.0.clone();
        window.update(cx, |c, _, _| c.send_layout(|req| ClientMsg::PaneClose { req: Some(req), pane: id, force: true }))?;
        for _ in 0..50 {
            pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
            if !panes_now(cx)?.iter().any(|p| p.0 == new.0) {
                break;
            }
        }
        set_zoom(&mut run, &agent_pane, true, cx).await?;
        window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, row);
        cx.notify();
    })?;
        draw(window, None, cx)?;
    }
    // Last: focusing the terminal pane moves the window off the zoomed agent pane.
    let focus_click = click(window, &native, &agent_name, row, labels[2], false, &mut run.connection, &mut run.layouts, cx).await?;
    let focused = window.update(cx, |c, _, _| c.focus.current.clone())?;
    ensure!(focus_click["opened"] == "focus" && focused.as_deref() == Some(term_pane.as_str()), "pane link: {focus_click}, focus {focused:?}");
    let report = json!({"row": row, "links": links, "link_menu": link_menu_report, "pane_click": focus_click, "focused": focused, "command_click": system_click, "file_command_click": file_system_click, "drag_selected": dragged_selection, "opened": opened});
    // The pane link took the keyboard to the terminal, which leaves the zoom kept but not shown
    // until the agent pane has the keyboard again; a press on the composer gives it back, as the
    // steps after this one type into the agent pane.
    draw(window, None, cx)?;
    let composer = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "composer"))?.ok_or_else(|| anyhow::anyhow!("no composer drawn"))?;
    let p = [f64::from(composer.0 + composer.2 / 2.), f64::from(composer.1 + composer.3 / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":p}));
    native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    tick(cx, 300).await;
    let focus_after = window.update(cx, |c, _, _| c.focus.current.clone())?;
    ensure!(focus_after == focus_before, "the links step left the keyboard on {focus_after:?}, it found it on {focus_before:?}");
    // The step leaves the grid as it found it: unzoomed.
    set_zoom(&mut run, &agent_pane, false, cx).await?;
    let mut frames_after = vec![];
    for _ in 0..30 {
        pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
        draw(window, None, cx)?;
        frames_after = window.update(cx, |c, _, _| c.state_json()["panes"].as_object().map(|m| m.iter().map(|(id, p)| (id.clone(), p["frame"].clone())).collect::<Vec<_>>()).unwrap_or_default())?;
        if frames_after == frames_before {
            break;
        }
    }
    let splits_after = window.update(cx, |c, _, _| c.splits_to(&agent_pane).into_iter().map(|s| format!("{}:{}:{}:{:.3}", s.id, if s.horizontal { "h" } else { "v" }, if s.first { "first" } else { "second" }, s.ratio)).collect::<Vec<_>>())?;
    ensure!(frames_after == frames_before && splits_after == splits_before, "the links step left the grid changed: frames before {frames_before:?}, after {frames_after:?}; splits above {agent_pane} before {splits_before:?}, after {splits_after:?}; zoom {}", window.update(cx, |c, _, _| c.state_json()["grid_motion"].clone())?);
    // Cost: a layout broadcast that changes no chip, and a turn that names files already answered,
    // leave every reply's links and every row's height as they were: the generation stays, no
    // column is measured again.
    let counts = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.state_json()["links"].clone());
    let (before, layouts_before) = (counts(cx)?, run.layouts);
    let split = window.update(cx, |c, _, _| c.splits_to(&agent_pane).first().map(|s| (s.id.clone(), s.ratio)))?;
    if let Some((id, ratio)) = &split {
        let set = std::process::Command::new(&cli_path)
            .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "pane", "ratio", id, &ratio.to_string()]).output()?;
        ensure!(set.status.success(), "pane ratio failed: {}", String::from_utf8_lossy(&set.stderr));
    }
    let again = format!("Links again: file {fixture}:2, pane {term_pane}.");
    let sent = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "send", &agent_pane, &again, "--timeout", "30"]).output()?;
    ensure!(sent.status.success(), "agent send failed: {}", String::from_utf8_lossy(&sent.stderr));
    let mut answered = false;
    for _ in 0..200 {
        pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
        draw(window, None, cx)?;
        let replied = window.update(cx, |c, _, _| c.transcripts.get(&agent_name).is_some_and(|t| t.state == "ready" && t.rows.iter().any(|r| matches!(&r.kind, Kind::Reply(t) if t.contains("Links again")))))?;
        if replied && !answered {
            answered = true;
        } else if answered && window.update(cx, |c, _, _| c.links.waiting() == 0)? {
            break;
        }
    }
    ensure!(answered, "no reply to the second links message");
    let after = counts(cx)?;
    let cost = json!({"layouts": run.layouts - layouts_before, "generation": after["generation"].as_u64().unwrap_or(0) - before["generation"].as_u64().unwrap_or(0),
        "remeasured": after["remeasured"].as_u64().unwrap_or(0) - before["remeasured"].as_u64().unwrap_or(0), "relinked": after["relinked"].as_u64().unwrap_or(0) - before["relinked"].as_u64().unwrap_or(0),
        "asked": after["asked"].as_u64().unwrap_or(0) - before["asked"].as_u64().unwrap_or(0), "sweeps": after["sweeps"].as_u64().unwrap_or(0) - before["sweeps"].as_u64().unwrap_or(0)});
    std::fs::write(output.join("links-cost.json"), cost.to_string())?;
    ensure!(cost["layouts"].as_u64().unwrap_or(0) > 0 && cost["generation"] == 0 && cost["remeasured"] == 0, "links cost over a turn and a layout: {cost}");
    // The second turn names only files answered before, so wheeld is asked nothing, unless the
    // minute's sweep fell inside it.
    ensure!(cost["asked"] == 0 || cost["sweeps"].as_u64().unwrap_or(0) > 0, "links asked wheeld again over a turn naming only answered files: {cost}");
    // wheeld watches the file it answered: deleted, its text stops being a link; written again,
    // the link returns, with nothing sent to the agent and no sweep waited for.
    for there in [false, true] {
        match there {
            false => std::fs::remove_file(&fixture)?,
            true => std::fs::write(&fixture, "fn main() {}\nfn two() {}\n")?,
        }
        let mut linked = !there;
        for _ in 0..100 {
            pump(&mut run.connection, 100, &mut run.layouts, window, cx).await?;
            window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, row);
        cx.notify();
    })?;
            draw(window, None, cx)?;
            linked = window.update(cx, |c, _, _| c.drawn_texts(&agent_name))?.iter().any(|d| d.row == row && d.links.iter().any(|(r, _)| &d.text[r.clone()] == "links-fixture.rs:2"));
            if linked == there {
                break;
            }
        }
        ensure!(linked == there, "the file was {} and its link {}", if there { "written again" } else { "deleted" }, if linked { "stayed" } else { "did not return" });
    }
    let mut report = report;
    report["cost"] = cost;
    report["watched"] = json!(true);
    Ok((run, report))
}

/// The link menu (wheel-h3z5.25): a control-click on a reply's file link opens Attach as context,
/// Copy ▸, Open in ▸ and Show in Finder; each Copy row puts its path on the clipboard, Open in lists
/// the code editors macOS offers then Default app, and Attach quotes the path at the top of the
/// draft. A page link offers Attach as context, Copy link and Open in ▸ Default browser, and a right
/// press on the diff turn's edit row opens the file menu for `src/a.rs`, whose relative path is
/// inside the space's folder. The hidden app opens nothing: Open in and Show in Finder record
/// `skipped`.
async fn link_menu(run: &mut Run, agent_pane: &str, agent_name: &str, row: usize, labels: [String; 2], fixture: &str, cx: &mut AsyncApp) -> Result<Value> {
    let (window, native, output) = (run.window, run.native.clone(), run.output.clone());
    let menu_now = |cx: &mut AsyncApp| -> Result<Value> { Ok(window.update(cx, |c, _, _| c.state_json()["link_menu"].clone())?) };
    let clipboard = |cx: &mut AsyncApp| cx.update(|app| app.read_from_clipboard().and_then(|i| i.text())).unwrap_or_default();
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    // A control-click on the middle of link `label`; the menu it opened.
    async fn open_on(window: ClientWindow, native: &Native, agent: &str, row: usize, label: &str, cx: &mut AsyncApp) -> Result<Value> {
        window.update(cx, |c, _, cx| {
        c.reveal(agent, row);
        cx.notify();
    })?;
        draw(window, None, cx)?;
        let drawn = window.update(cx, |c, _, _| c.drawn_texts(agent))?;
        let d = drawn.iter().find(|d| d.row == row && d.links.iter().any(|(r, _)| &d.text[r.clone()] == label)).ok_or_else(|| anyhow::anyhow!("no link {label}"))?;
        let (r, _) = d.links.iter().find(|(r, _)| &d.text[r.clone()] == label).unwrap();
        let at = window.update(cx, |c, _, _| c.text_point(agent, d.row, d.block, r.start + label.len() / 2))?.ok_or_else(|| anyhow::anyhow!("no point for {label}"))?;
        let p = [f64::from(at.0) + 2., f64::from(at.1)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p,"control":true}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p,"control":true}));
        tick(cx, 150).await;
        draw(window, None, cx)?;
        let menu = window.update(cx, |c, _, _| c.state_json()["link_menu"].clone())?;
        ensure!(!menu["open"].is_null(), "a control-click on {label} at {p:?} opened no link menu; message menu {}", window.update(cx, |c, _, _| c.state_json()["message_menu"].clone())?);
        Ok(menu)
    }
    // Press item `id` of the open menu (or its open submenu); the menu after.
    async fn pick(window: ClientWindow, native: &Native, press: &dyn Fn(&Native, (f32, f32, f32, f32)), agent: &str, id: &str, cx: &mut AsyncApp) -> Result<Value> {
        let b = window.update(cx, |c, _, _| c.control_bounds(agent, &format!("link-menu:{id}")))?.ok_or_else(|| anyhow::anyhow!("the link menu drew no {id}"))?;
        press(native, b);
        tick(cx, 150).await;
        draw(window, None, cx)?;
        Ok(window.update(cx, |c, _, _| c.state_json()["link_menu"].clone())?)
    }
    let (web, file) = (labels[0].as_str(), labels[1].as_str());
    let mut report = json!({});
    // The file link's menu, and each Copy row.
    let menu = open_on(window, &native, agent_name, row, file, cx).await?;
    let want = ["Attach as context", "Copy ▸", "-", "Open in ▸", "Show in Finder"];
    ensure!(menu["open"]["kind"] == "file" && menu["open"]["link"] == fixture && menu["open"]["items"] == json!(want), "the file link's menu: {menu}");
    draw(window, Some(output.join("client-link-menu.png")), cx)?;
    report["file_items"] = menu["open"]["items"].clone();
    let folder = menu["open"]["folder"].as_str().unwrap_or_default().to_owned();
    let relative = wheel_gpui::link_menu::relative_to(fixture, &folder);
    for (id, text) in [("copy-absolute", fixture.to_owned()), ("copy-relative", relative.clone()), ("copy-filename", "links-fixture.rs".to_owned())] {
        open_on(window, &native, agent_name, row, file, cx).await?;
        let sub = pick(window, &native, &press, agent_name, "copy", cx).await?;
        ensure!(sub["open"]["sub"] == "copy" && sub["open"]["submenus"]["copy"] == json!(["Absolute path", "Relative path", "Filename"]), "Copy opened {sub}");
        if id == "copy-absolute" {
            draw(window, Some(output.join("client-link-menu-copy.png")), cx)?;
        }
        let after = pick(window, &native, &press, agent_name, id, cx).await?;
        let copied = clipboard(cx);
        ensure!(after["open"].is_null() && copied == text && after["last"]["action"] == id, "Copy ▸ {id}: clipboard {copied:?}, want {text:?}; menu {after}");
        report[id] = json!(copied);
    }
    report["folder"] = json!(folder);
    // Open in: the editors, a separator, Default app; each opens nothing in the hidden app.
    open_on(window, &native, agent_name, row, file, cx).await?;
    let sub = pick(window, &native, &press, agent_name, "open", cx).await?;
    let lines = sub["open"]["submenus"]["open"].clone();
    let editors = sub["open"]["editors"].clone();
    let names: Vec<Value> = editors.as_array().cloned().unwrap_or_default().iter().map(|e| e["name"].clone()).collect();
    let mut want_lines = names.clone();
    if !names.is_empty() {
        want_lines.push(json!("-"));
    }
    want_lines.push(json!("Default app"));
    ensure!(sub["open"]["sub"] == "open" && lines == json!(want_lines), "Open in opened {sub}");
    draw(window, Some(output.join("client-link-menu-open.png")), cx)?;
    report["open_in"] = lines;
    let after = pick(window, &native, &press, agent_name, "open-default", cx).await?;
    ensure!(after["last"]["url"] == format!("file://{fixture}").as_str() && after["last"]["skipped"] == true, "Default app: {after}");
    report["default_app"] = after["last"].clone();
    if let Some(bundle) = editors.get(0).and_then(|e| e["bundle"].as_str()) {
        open_on(window, &native, agent_name, row, file, cx).await?;
        pick(window, &native, &press, agent_name, "open", cx).await?;
        let after = pick(window, &native, &press, agent_name, &format!("open-app:{bundle}"), cx).await?;
        ensure!(after["last"]["app"]["bundle"] == bundle && after["last"]["skipped"] == true, "Open in {bundle}: {after}");
        report["open_editor"] = after["last"].clone();
    }
    open_on(window, &native, agent_name, row, file, cx).await?;
    let after = pick(window, &native, &press, agent_name, "reveal", cx).await?;
    ensure!(after["open"].is_null() && after["last"]["action"] == "reveal" && after["last"]["skipped"] == true, "Show in Finder: {after}");
    report["reveal"] = after["last"].clone();
    // Attach as context quotes the path at the top of the draft.
    let pane_draft = |cx: &mut AsyncApp| -> Result<String> { Ok(window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane]["draft"].as_str().unwrap_or_default().to_owned())?) };
    open_on(window, &native, agent_name, row, file, cx).await?;
    pick(window, &native, &press, agent_name, "attach", cx).await?;
    let draft = pane_draft(cx)?;
    ensure!(draft == format!("> {fixture}\n\n"), "after Attach as context the draft is {draft:?}");
    report["attached_draft"] = json!(draft);
    erase(&native, draft.chars().count(), cx).await;
    ensure!(pane_draft(cx)?.is_empty(), "the attached path did not erase: {:?}", pane_draft(cx)?);
    // The page link's menu.
    let menu = open_on(window, &native, agent_name, row, web, cx).await?;
    ensure!(menu["open"]["kind"] == "web" && menu["open"]["items"] == json!(["Attach as context", "Copy link", "-", "Open in ▸"]), "the page link's menu: {menu}");
    report["web_items"] = menu["open"]["items"].clone();
    let after = pick(window, &native, &press, agent_name, "copy-link", cx).await?;
    ensure!(clipboard(cx) == web, "Copy link put {:?} on the clipboard; {after}", clipboard(cx));
    open_on(window, &native, agent_name, row, web, cx).await?;
    let sub = pick(window, &native, &press, agent_name, "open", cx).await?;
    ensure!(sub["open"]["submenus"]["open"] == json!(["Default browser"]), "the page's Open in: {sub}");
    draw(window, Some(output.join("client-link-menu-web.png")), cx)?;
    let after = pick(window, &native, &press, agent_name, "open-default", cx).await?;
    ensure!(after["last"]["url"] == web && after["last"]["skipped"] == true, "Default browser: {after}");
    report["default_browser"] = after["last"].clone();
    // A right press on the diff turn's edit row opens the file menu for the file it changed.
    let edit_row = window.update(cx, |c, _, _| c.transcripts[agent_name].rows.iter().rposition(|r| matches!(&r.kind, Kind::Tool { content, .. } if ToolRow::diff_paths(content) == ["src/a.rs"])))?
        .ok_or_else(|| anyhow::anyhow!("no edit row for src/a.rs"))?;
    // The call is drawn inside its turn's work line (wheel-y7ms.3), which a press opens.
    let lines = window.update(cx, |c, _, _| c.state_json()["chat_lines"][agent_name].clone())?;
    let host = lines.as_array().and_then(|a| a.iter().find(|l| l["item"] == "work" && l["rows"].as_array().is_some_and(|r| r.iter().any(|x| x.as_u64() == Some(edit_row as u64)))))
        .and_then(|l| l["rows"][0].as_u64()).ok_or_else(|| anyhow::anyhow!("no work line holds edit row {edit_row}: {lines}"))? as usize;
    window.update(cx, |c, _, cx| {
        c.reveal(agent_name, host);
        cx.notify();
    })?;
    for _ in 0..20 {
        draw(window, None, cx)?;
        if window.update(cx, |c, _, _| c.control_bounds(agent_name, &format!("line:{host}")))?.is_some() {
            break;
        }
    }
    press_named(&native, window, agent_name, &format!("line:{host}"), cx).await?;
    let mut b = None;
    for _ in 0..20 {
        draw(window, None, cx)?;
        b = window.update(cx, |c, _, _| c.control_bounds(agent_name, &format!("edit:{edit_row}")))?;
        if b.is_some() {
            break;
        }
    }
    let b = b.ok_or_else(|| anyhow::anyhow!("edit row {edit_row} recorded no bounds"))?;
    let at = gpui::point(gpui::px(b.0 + 30.), gpui::px(b.1 + b.3 / 2.));
    let any: gpui::AnyWindowHandle = window.into();
    any.update(cx, |_, w, cx| {
        w.dispatch_event(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: gpui::MouseButton::Right, position: at, modifiers: Default::default(), click_count: 1, first_mouse: false }), cx);
        w.dispatch_event(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Right, position: at, modifiers: Default::default(), click_count: 1 }), cx);
    })?;
    tick(cx, 100).await;
    draw(window, None, cx)?;
    let menu = menu_now(cx)?;
    ensure!(menu["open"]["kind"] == "file" && menu["open"]["link"].as_str().is_some_and(|l| l.ends_with("/src/a.rs")) && menu["open"]["items"] == json!(want), "a right press on edit row {edit_row}: {menu}");
    pick(window, &native, &press, agent_name, "copy", cx).await?;
    let after = pick(window, &native, &press, agent_name, "copy-relative", cx).await?;
    ensure!(clipboard(cx) == "src/a.rs", "Copy ▸ Relative path on the edit row put {:?} on the clipboard; {after}", clipboard(cx));
    report["edit_row"] = json!({"row": edit_row, "link": menu["open"]["link"], "relative": clipboard(cx)});
    // Escape closes an open menu; no step opened a link.
    open_on(window, &native, agent_name, row, file, cx).await?;
    native.call(json!({"op":"post_key","text":"\u{1b}","code":53}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    ensure!(menu_now(cx)?["open"].is_null(), "Escape left the link menu open");
    ensure!(window.update(cx, |c, _, _| c.links.last.is_none())?, "a link menu press opened the link: {:?}", window.update(cx, |c, _, _| c.links.last.clone())?);
    Ok(report)
}

/// Cards in the transcript (wheel-0but.6): `wheel agent card` puts a terminal pane, the agent's
/// own pane and the fixture's HTML artifact in the agent's transcript; each is a row, the artifact
/// card opens a page view under its page id inside the column with the page loaded, and the view
/// closes once the card scrolls away. While the agent waits on a request, its own pane's card
/// draws the request's buttons and a press on its Allow answers it (wheel-0but.7); a press on
/// the terminal card's Open focuses the terminal pane.
async fn transcript_cards(run: Run, agent_pane: String, agent_name: String, cli_path: String, term: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let card = |args: &[&str]| -> Result<()> {
        let mut all = vec!["--url".to_owned(), default_url(), "--token-file".to_owned(), default_token_file().to_string_lossy().into_owned(), "agent".to_owned(), "card".to_owned(), "--agent".to_owned(), agent_pane.clone()];
        all.extend(args.iter().map(|a| a.to_string()));
        let out = std::process::Command::new(&cli_path).args(&all).output()?;
        ensure!(out.status.success(), "wheel agent card {args:?} failed: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok(())
    };
    card(&["--pane", &term])?;
    card(&["--pane", &agent_pane])?;
    let cards = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| t.rows.iter().enumerate().filter_map(|(i, r)| match &r.kind { Kind::Card(card) => Some((i, card.clone())), _ => None }).collect::<Vec<_>>()).unwrap_or_default());
    // The grid the earlier steps left gives the agent pane too little height for its column to show
    // a 240 pt card, so its nearest top/bottom split gives it room here and gets its ratio back at the end.
    let set_ratio = |id: &str, ratio: f64| -> Result<()> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "pane", "ratio", id, &ratio.to_string()]).output()?;
        ensure!(out.status.success(), "pane ratio {id} {ratio}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(())
    };
    let roomed = window.update(cx, |c, _, _| c.splits_to(&agent_pane).into_iter().rev().find(|s| !s.horizontal))?;
    if let Some(step) = &roomed {
        set_ratio(&step.id, if step.first { 0.8 } else { 0.2 })?;
        for _ in 0..50 {
            pump(&mut connection, 50, &mut layouts, window, cx).await?;
            draw(window, None, cx)?;
            let h = window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()]["frame"][3].as_f64().unwrap_or(0.))?;
            if h > 400. {
                break;
            }
        }
    }
    // The pane card holding a request card is taller than the agent pane the grid leaves, so the pane is zoomed for the
    // presses and unzoomed after them.
    window.update(cx, |c, _, _| c.toggle_zoom(&agent_pane))?;
    settle_zoom(true, &mut connection, &mut layouts, window, cx).await?;
    // The agent's own pane card draws the request it waits on, and its Allow answers it.
    connection.send.send(wheel_gpui::daemon::frame(&ClientMsg::AgentSend { req: None, agent: agent_name.clone(), text: "permission described".into() }))?;
    let mut card_allow = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        let rows = cards(cx)?;
        // The request card above the composer leaves the column little room, so the card's row is scrolled into view.
        if let Some(&(ix, _)) = rows.get(1) {
            window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, ix);
        cx.notify();
    })?;
        }
        let allow = window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()]["perm_card"]["buttons"].as_array()
            .and_then(|b| b.iter().find(|b| b["prominent"] == true).and_then(|b| b["id"].as_str().map(str::to_owned))))?;
        // The pane card holds no request card: the request is answered from the one above the composer, and no card
        // draws a second Allow.
        if let (Some(_), Some(allow)) = (rows.get(1), allow) {
            let drawn = window.update(cx, |c, _, _| c.controls_drawn(&agent_name))?;
            let allows: Vec<_> = drawn.iter().filter(|(id, _)| *id == format!("perm:{allow}")).collect();
            ensure!(!drawn.iter().any(|(id, _)| id.starts_with("card-perm:")), "a pane card drew a request card: {drawn:?}");
            if let [(_, b)] = allows.as_slice() {
                card_allow = Some((format!("perm:{allow} above the composer"), *b));
                break;
            }
        }
    }
    let Some(card_allow) = card_allow else {
        let (perms, buttons, drawn, leaf) = window.update(cx, |c, _, _| (
            c.perms.iter().map(|p| (p.agent.clone(), p.id.clone())).collect::<Vec<_>>(),
            c.state_json()["panes"][agent_pane.as_str()]["perm_card"].clone(),
            c.controls_drawn(&agent_name).into_iter().filter(|(id, _)| id.starts_with("card")).collect::<Vec<_>>(),
            (c.state_json()["panes"][agent_pane.as_str()]["kind"].clone(), c.state_json()["panes"][agent_pane.as_str()]["agent"].clone(), c.column_scroll(&agent_name)),
        ))?;
        anyhow::bail!("the agent pane drew no single Allow above its composer for the request; cards {:?}; agent {agent_name} pane {agent_pane} leaf {leaf:?}; perms {perms:?}; perm_card {buttons}; card controls {drawn:?}", cards(cx).ok());
    };
    let (card_allow, b) = card_allow;
    let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":p}));
    native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    tick(cx, 150).await;
    draw(window, None, cx)?;
    let mut answered = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.perms.iter().all(|p| p.agent != agent_name))? {
            answered = true;
            break;
        }
    }
    if !answered {
        let (presses, frame, controls) = window.update(cx, |c, _, _| (c.presses.clone(), c.state_json()["panes"][agent_pane.as_str()]["frame"].clone(),
            c.controls_drawn(&agent_name).into_iter().filter(|(id, _)| id.starts_with("perm") || id.starts_with("card") || id == "composer").collect::<Vec<_>>()))?;
        anyhow::bail!("a press on the card's {card_allow} at {b:?} left the request waiting; presses {presses:?}; pane frame {frame}; controls {controls:?}");
    }
    // Open on the terminal's card focuses the terminal pane.
    let open_row = cards(cx)?.first().map(|r| r.0).ok_or_else(|| anyhow::anyhow!("no terminal card"))?;
    let open = format!("card-open:{open_row}");
    for _ in 0..20 {
        window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, open_row);
        cx.notify();
    })?;
        draw(window, None, cx)?;
        if window.update(cx, |c, _, _| c.control_bounds(&agent_name, &open))?.is_some() {
            break;
        }
        tick(cx, 50).await;
    }
    press_named(&native, window, &agent_name, &open, cx).await?;
    let opened = window.update(cx, |c, _, _| c.state_json()["focus_key"].as_str().map(str::to_owned))?;
    ensure!(opened.as_deref().is_some_and(|k| k == term || k.starts_with(&format!("{term}/"))), "Open on the terminal card left the focus at {opened:?}, not the terminal pane {term}");
    // Open showed the terminal's space; back in the agent's, its zoomed pane is unzoomed.
    window.update(cx, |c, _, _| c.show_pane(&agent_pane))?;
    draw(window, None, cx)?;
    if let Some(zoomed) = window.update(cx, |c, _, _| c.state_json()["grid_motion"]["zoomed"].as_str().map(str::to_owned))? {
        window.update(cx, |c, _, _| c.toggle_zoom(&zoomed))?;
    }
    settle_zoom(false, &mut connection, &mut layouts, window, cx).await?;
    card(&["--artifact", "fixture-html"])?;
    let missing = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "card", "--agent", &agent_pane, "--artifact", "no-such-artifact"]).output()?;
    let refusal = String::from_utf8_lossy(&missing.stderr).trim().to_owned();
    ensure!(!missing.status.success() && refusal.contains("no artifact no-such-artifact"), "a card for a missing artifact: {refusal}");
    let mut rows = vec![];
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        rows = cards(cx)?;
        if rows.len() >= 3 {
            break;
        }
    }
    ensure!(rows.len() == 3, "three card rows, got {rows:?}");
    let (artifact_row, page_id) = match &rows[2] {
        (i, wheel_proto::CardRef::Artifact { id, .. }) => (*i, id.clone()),
        other => anyhow::bail!("the third card is not the artifact: {other:?}"),
    };
    ensure!(matches!(&rows[0].1, wheel_proto::CardRef::Pane { pane } if *pane == term), "{rows:?}");
    window.update(cx, |c, _, _| c.follow_end(&agent_name))?;
    // An artifact card is a link: no page until it is clicked.
    let link = format!("card-link:{artifact_row}");
    for _ in 0..20 {
        window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, artifact_row);
        cx.notify();
    })?;
        draw(window, None, cx)?;
        if window.update(cx, |c, _, _| c.control_bounds(&agent_name, &link))?.is_some() {
            break;
        }
        tick(cx, 50).await;
    }
    let closed = window.update(cx, |c, _, _| c.state_json()["card_views"].clone())?;
    ensure!(!closed.as_array().is_some_and(|v| v.iter().any(|v| v["id"] == json!(page_id))), "an unclicked artifact card opened its page: {closed}");
    press_named(&native, window, &agent_name, &link, cx).await?;
    window.update(cx, |c, _, _| c.follow_end(&agent_name))?;
    let mut views = Value::Null;
    for _ in 0..50 {
        pump(&mut connection, 50, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        views = window.update(cx, |c, _, _| c.state_json()["card_views"].clone())?;
        if views.as_array().is_some_and(|v| v.iter().any(|v| v["id"] == json!(page_id) && v["hidden"] == false)) {
            break;
        }
    }
    let view = views.as_array().and_then(|v| v.iter().find(|v| v["id"] == json!(page_id)).cloned()).ok_or_else(|| anyhow::anyhow!("no card view for {page_id}: {views}"))?;
    let (pane_state, column, motion) = window.update(cx, |c, _, _| (c.state_json()["panes"][agent_pane.as_str()].clone(), c.column_scroll(&agent_name), c.state_json()["grid_motion"].clone()))?;
    ensure!(view["hidden"] == false && view["rect"][3].as_f64() == Some(f64::from(wheel_gpui::view::CARD_PAGE_H)), "the card view: {view}; agent pane frame {}, column scroll {column:?}, rows {}, artifact row {artifact_row}, grid motion {motion}", pane_state["frame"], window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map_or(0, |t| t.rows.len()))?);
    let pane_frame = window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()]["frame"].clone())?;
    let (px0, pw) = (pane_frame[0].as_f64().unwrap_or(0.), pane_frame[2].as_f64().unwrap_or(0.));
    let (vx, vw) = (view["rect"][0].as_f64().unwrap_or(-1.), view["rect"][2].as_f64().unwrap_or(-1.));
    ensure!(vx >= px0 && vx + vw <= px0 + pw + 0.5, "the card view {view} must sit inside the agent pane {pane_frame}");
    let s = wait(&native, "the card's page", |s| web_ready(s, &page_id), cx).await?;
    let bridge_entry = s["panes"][page_id.as_str()].clone();
    // A file written into its folder loads the card's page again.
    let card_file = PathBuf::from(std::env::var("WHEEL_CLIENT_HTML")?).join("index.html");
    std::fs::write(&card_file, std::fs::read_to_string(&card_file)? + "\n")?;
    let card_loads = |s: &Value| s["panes"][page_id.as_str()]["loads"].as_array().map_or(0, Vec::len);
    let loaded = card_loads(&s);
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if card_loads(&native.status()) > loaded {
            break;
        }
    }
    let card_loads = card_loads(&native.status());
    ensure!(card_loads == loaded + 1, "the card's page had loaded {loaded} times and one change to its file made it {card_loads}");
    draw(window, Some(output.join("client-cards.png")), cx)?;
    shot(&native, &output.join("cards"), cx).await?;
    // Zoomed, so the cards are drawn at a readable size: the GPUI frame with the card's page view
    // pasted at its visible rect, as `/window/snapshot` composes native views.
    let zoom = |cx: &mut AsyncApp| -> Result<()> {
        let f: Vec<f64> = window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()]["header_buttons"]["zoom"]["frame"].clone())?
            .as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        ensure!(f.len() == 4, "no zoom button on {agent_pane}");
        let p = [f[0] + f[2] / 2., f[1] + f[3] / 2.];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
        Ok(())
    };
    zoom(cx)?;
    let mut zoomed_view = Value::Null;
    for _ in 0..60 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        window.update(cx, |c, _, _| c.follow_end(&agent_name))?;
        draw(window, None, cx)?;
        let s = window.update(cx, |c, _, _| c.state_json())?;
        zoomed_view = s["card_views"].as_array().and_then(|v| v.iter().find(|v| v["id"] == json!(page_id)).cloned()).unwrap_or(Value::Null);
        if s["grid_motion"]["moving"] != true && !s["grid_motion"]["zoomed"].is_null() && zoomed_view["hidden"] == false && zoomed_view["holes"].as_array().is_some_and(|h| h.is_empty()) {
            break;
        }
    }
    wait(&native, "the card's page after the zoom", |s| web_ready(s, &page_id), cx).await?;
    draw(window, Some(output.join("client-cards-zoomed.png")), cx)?;
    shot(&native, &output.join("cards-zoomed"), cx).await?;
    let composite = output.join("client-cards-composite.png");
    {
        let mut frame = image::open(output.join("client-cards-zoomed.png"))?.to_rgba8();
        let width = window.update(cx, |_, w, _| f32::from(w.viewport_size().width))?;
        let scale = frame.width() as f64 / f64::from(width.max(1.));
        let r: Vec<f64> = zoomed_view["rect"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        ensure!(r.len() == 4, "the zoomed card view: {zoomed_view}");
        let page = image::open(output.join("cards-zoomed").join(format!("{page_id}-web.png")))?.to_rgba8();
        let page = image::imageops::resize(&page, (r[2] * scale) as u32, (r[3] * scale) as u32, image::imageops::FilterType::Triangle);
        image::imageops::overlay(&mut frame, &page, (r[0] * scale) as i64, (r[1] * scale) as i64);
        frame.save(&composite)?;
    }
    zoom(cx)?;
    for _ in 0..30 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        let motion = window.update(cx, |c, _, _| c.state_json()["grid_motion"].clone())?;
        if motion["moving"] != true && motion["zoomed"].is_null() {
            break;
        }
    }
    // Scrolled to the first row, the artifact card is no longer drawn and its view closes.
    window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, 0);
        cx.notify();
    })?;
    let mut closed = false;
    for _ in 0..20 {
        draw(window, None, cx)?;
        tick(cx, 50).await;
        let v = window.update(cx, |c, _, _| c.state_json()["card_views"].clone())?;
        if v.as_array().is_some_and(|v| v.iter().all(|v| v["id"] != json!(page_id) || v["hidden"] == true)) {
            closed = true;
            break;
        }
    }
    ensure!(closed, "the card view stayed after its row scrolled away");
    if let Some(step) = &roomed {
        set_ratio(&step.id, step.ratio)?;
        pump(&mut connection, 300, &mut layouts, window, cx).await?;
    }
    window.update(cx, |c, _, _| c.follow_end(&agent_name))?;
    let report = json!({"rows": rows.iter().map(|(i, c)| json!({"row": i, "card": c})).collect::<Vec<_>>(), "card_allow": card_allow, "card_open_focus": opened, "artifact_row": artifact_row, "view": view, "bridge": bridge_entry, "pane_frame": pane_frame, "zoomed_view": zoomed_view, "composite": composite, "missing_refused": refusal, "closed_when_scrolled_away": closed});
    std::fs::write(output.join("cards-report.json"), serde_json::to_string_pretty(&report)?)?;
    Ok((Run { connection, layouts, window, native, markers, output }, report))
}

/// The footer under the composer: the context meter, the config controls and their menus,
/// tooltips, and whole items in a narrow pane.
async fn footer(run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // The composer row carries the model chip, the settings button and the context ring (design §8.1): the ring reads three turns answered, 10,000 tokens each of a 200,000
    // window. The status line under it shows status only: the directory and the agent's home. A click on the ring
    // reads the raw figures; a click on a control opens its menu; picking a value asks wheeld
    // and the control follows the agent's own list.
    let footer_before = window.update(cx, |c, _, _| c.footer_texts(&agent_name))?;
    let context_text = window.update(cx, |c, _, _| c.context_text(&agent_name))?.unwrap_or_default();
    ensure!(context_text.ends_with('%') && context_text != "0%", "the context ring after three turns reads {context_text:?}");
    let bounds = |cx: &mut AsyncApp, id: &str| window.update(cx, |c, _, _| c.control_bounds(&agent_name, id));
    let (composer_b, model_b, ring_b, settings_b) = (bounds(cx, "composer")?, bounds(cx, "model")?, bounds(cx, "context")?, bounds(cx, "settings")?);
    let inside = |b: Option<(f32, f32, f32, f32)>, outer: (f32, f32, f32, f32)| b.is_some_and(|b| b.0 >= outer.0 && b.1 >= outer.1 && b.0 + b.2 <= outer.0 + outer.2 + 0.5 && b.1 + b.3 <= outer.1 + outer.3 + 0.5);
    let composer_b = composer_b.ok_or_else(|| anyhow::anyhow!("the composer was not drawn"))?;
    ensure!(inside(model_b, composer_b) && inside(ring_b, composer_b) && inside(settings_b, composer_b), "the settings {settings_b:?}, the model {model_b:?} and the ring {ring_b:?} are not in the composer row {composer_b:?}");
    ensure!(settings_b.zip(ring_b).is_some_and(|(m, r)| m.0 + m.2 <= r.0), "the settings button {settings_b:?} is not left of the ring {ring_b:?}");
    ensure!(model_b.zip(settings_b).is_some_and(|(m, o)| m.0 + m.2 <= o.0 && (m.1 - o.1).abs() < 0.5), "the model {model_b:?} is not beside the settings button {settings_b:?}, left of it");
    // The draft has the first row to itself; the buttons sit on the row under it.
    let draft_b = bounds(cx, "draft")?.ok_or_else(|| anyhow::anyhow!("the draft was not drawn"))?;
    ensure!([model_b, ring_b].iter().all(|b| b.is_some_and(|b| b.1 >= draft_b.1 + draft_b.3)), "the model {model_b:?} or the ring {ring_b:?} is not under the draft {draft_b:?}");
    // The status line holds its items alone: nothing it draws is a control.
    let footer_ids: Vec<String> = window.update(cx, |c, _, _| c.controls_drawn(&agent_name))?.into_iter().filter(|(_, b)| b.1 >= composer_b.1 + composer_b.3).map(|(id, _)| id).collect();
    ensure!(footer_ids.iter().all(|id| id.starts_with("footer:")), "the status line draws more than status: {footer_ids:?}");
    ensure!(footer_before.iter().any(|d| d.starts_with('~') || d.starts_with('/')), "no directory in the footer: {footer_before:?}");
    let controls = window.update(cx, |c, _, _| c.config_controls(&agent_name))?;
    ensure!(controls.first().is_some_and(|(id, _)| id == "model") && controls.iter().any(|(id, _)| id == "mode"), "config controls drawn: {controls:?}");
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    let meter = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "context"))?.ok_or_else(|| anyhow::anyhow!("the context meter was not drawn"))?;
    press(&native, meter);
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let raw_text = window.update(cx, |c, _, _| c.context_text(&agent_name))?.unwrap_or_default();
    ensure!(raw_text.contains(" / "), "the ring after a click reads {raw_text:?}, wanted the raw figures");
    draw(window, Some(output.join("client-footer.png")), cx)?;
    let model = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "model"))?.ok_or_else(|| anyhow::anyhow!("the model control was not drawn"))?;
    press(&native, model);
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let menu = window.update(cx, |c, _, _| c.open_menu())?;
    ensure!(menu == Some((agent_name.clone(), "model".into())), "after a click on the model control the open menu is {menu:?} (model at {model:?}, meter at {meter:?}, viewport {:?}, presses {:?})", window.update(cx, |_, w, _| w.viewport_size())?, window.update(cx, |c, _, _| c.presses.clone())?);
    draw(window, Some(output.join("client-config-menu.png")), cx)?;
    // Its bottom row sits on the chip: the menu opens from the chip, never ~40 pt above it.
    let rows: Vec<(String, (f32, f32, f32, f32))> = window.update(cx, |c, _, _| c.controls_drawn(&agent_name))?.into_iter().filter(|(id, _)| id.starts_with("model:") || id.starts_with("account:")).collect();
    ensure!(rows.last().is_some_and(|(_, b)| b.1 + b.3 <= model.1 + 0.5 && model.1 - (b.1 + b.3) < 12. && (b.0 - model.0).abs() < 12.), "the model menu's last row {:?} is not just above the model chip {model:?}", rows.last());
    let before_set = controls.iter().find(|(id, _)| id == "model").map(|(_, t)| t.clone()).unwrap_or_default();
    let haiku = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "model:haiku"))?.ok_or_else(|| anyhow::anyhow!("the menu drew no haiku item"))?;
    press(&native, haiku);
    tick(cx, 200).await;
    let mut model_now = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        model_now = window.update(cx, |c, _, _| c.transcripts.get(&agent_name).and_then(|t| t.config.iter().find(|o| o.id == "model")).and_then(|o| match &o.kind { wheel_proto::ConfigKind::Select { current, .. } => Some(current.clone()), _ => None }))?;
        if model_now.as_deref() == Some("haiku") {
            break;
        }
    }
    ensure!(model_now.as_deref() == Some("haiku"), "the model after setting it to haiku is {model_now:?}");
    ensure!(window.update(cx, |c, _, _| c.open_menu())?.is_none(), "the menu stayed open after a pick");
    let model_after = window.update(cx, |c, _, _| c.config_controls(&agent_name))?.into_iter().find(|(id, _)| id == "model").map(|(_, t)| t).unwrap_or_default();
    press(&native, meter);
    tick(cx, 200).await;
    draw(window, None, cx)?;
    // The menu from the keyboard (wheel-ynjo.21): reopened, it starts on the value in force
    // (Haiku, the last of default, sonnet, haiku); Up moves to Sonnet and Return picks it.
    let model = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "model"))?.ok_or_else(|| anyhow::anyhow!("the model control was not drawn after the pick"))?;
    press(&native, model);
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let row_opened = window.update(cx, |c, _, _| (c.open_menu(), c.menu_row()))?;
    ensure!(row_opened == (Some((agent_name.clone(), "model".into())), 2), "the reopened model menu (menu, row) is {row_opened:?}, wanted the model menu on row 2 (Haiku)");
    native.call(json!({"op":"post_key","text":"\u{f700}","code":126}));
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let row_up = window.update(cx, |c, _, _| c.menu_row())?;
    ensure!(row_up == 1, "after Up the menu is on row {row_up}, wanted 1 (presses {:?})", window.update(cx, |c, _, _| c.presses.clone())?);
    draw(window, Some(output.join("client-config-menu-keys.png")), cx)?;
    native.call(json!({"op":"post_key","text":"\r","code":36}));
    let mut model_keyed = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        model_keyed = window.update(cx, |c, _, _| c.transcripts.get(&agent_name).and_then(|t| t.config.iter().find(|o| o.id == "model")).map(wheel_gpui::footer::control_current))?;
        if model_keyed.as_deref() == Some("sonnet") {
            break;
        }
    }
    ensure!(model_keyed.as_deref() == Some("sonnet"), "after Return on row 1 the model is {model_keyed:?}, wanted sonnet");
    ensure!(window.update(cx, |c, _, _| c.open_menu())?.is_none(), "the menu stayed open after Return");
    draw(window, None, cx)?;
    // The settings popover holds every control but the model, and stays open while one is set.
    let settings = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "settings"))?.ok_or_else(|| anyhow::anyhow!("the settings button was not drawn"))?;
    press(&native, settings);
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let opened = window.update(cx, |c, _, _| c.open_menu())?;
    ensure!(opened == Some((agent_name.clone(), "settings".into())), "after a click on the settings button the open menu is {opened:?}");
    draw(window, Some(output.join("client-settings-popover.png")), cx)?;
    let (mode_id, other) = window.update(cx, |c, _, _| {
        let o = c.transcripts.get(&agent_name).and_then(|t| t.config.iter().find(|o| o.id == "mode"))?;
        let current = wheel_gpui::footer::control_current(o);
        let other = wheel_gpui::footer::control_choices(o).into_iter().map(|(v, _)| v).find(|v| *v != current)?;
        Some((o.id.clone(), other))
    })?.ok_or_else(|| anyhow::anyhow!("the agent offers no second mode to pick"))?;
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&agent_name, "model:haiku"))?.is_none(), "the settings popover lists the model");
    let segment = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("{mode_id}:{other}")))?.ok_or_else(|| anyhow::anyhow!("the popover drew no {mode_id}:{other} segment"))?;
    press(&native, segment);
    let mut mode_now = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        mode_now = window.update(cx, |c, _, _| c.transcripts.get(&agent_name).and_then(|t| t.config.iter().find(|o| o.id == mode_id)).map(wheel_gpui::footer::control_current))?;
        if mode_now.as_deref() == Some(other.as_str()) {
            break;
        }
    }
    ensure!(mode_now.as_deref() == Some(other.as_str()), "the mode after a click on its segment is {mode_now:?}, wanted {other}");
    draw(window, None, cx)?;
    ensure!(window.update(cx, |c, _, _| c.open_menu())?.is_some(), "the settings popover closed after a pick");
    press(&native, settings);
    tick(cx, 200).await;
    ensure!(window.update(cx, |c, _, _| c.open_menu())?.is_none(), "a second click on the settings button left the popover open");
    // Tooltips: resting the pointer on the meter, a control and the pane's status dot shows the
    // Swift client's words for each.
    let any: gpui::AnyWindowHandle = window.into();
    let mut tips = serde_json::Map::new();
    let idle_label = wheel_gpui::status::label(&wheel_proto::PaneStatus::Idle);
    let (status_label, context_help, model_help) = window.update(cx, |c, _, _| {
        let t = c.transcripts.get(&agent_name);
        (c.pane_status(&agent_pane).map(|s| wheel_gpui::status::label(&s)),
         t.and_then(|t| t.context.as_ref()).map(wheel_gpui::footer::help_text),
         t.and_then(|t| t.config.iter().find(|o| o.id == "model")).map(wheel_gpui::footer::control_help))
    })?;
    for (what, owner, control, want) in [("context", agent_name.as_str(), "context", context_help), ("model", agent_name.as_str(), "model", model_help), ("dot", agent_pane.as_str(), "status-dot", status_label)] {
        // An idle pane's tile carries no mark, so there is nothing to hover.
        if what == "dot" && want.as_deref() == Some(idle_label.as_str()) {
            ensure!(window.update(cx, |c, _, _| c.control_bounds(owner, control))?.is_none(), "an idle pane drew a status mark");
            continue;
        }
        let b = window.update(cx, |c, _, _| c.control_bounds(owner, control))?.ok_or_else(|| anyhow::anyhow!("{control} was not drawn for a hover"))?;
        let position = gpui::point(gpui::px(b.0 + b.2 / 2.), gpui::px(b.1 + b.3 / 2.));
        wheel_gpui::tooltip::take_shown();
        let mut shown = None;
        for _ in 0..20 {
            any.update(cx, |_, w, cx| {
                w.dispatch_event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: Default::default() }), cx);
                w.draw(cx).clear();
            })?;
            tick(cx, 100).await;
            if let Some(text) = wheel_gpui::tooltip::take_shown() {
                shown = Some(text);
                break;
            }
        }
        if what == "context" {
            draw(window, Some(output.join("client-footer-tooltip.png")), cx)?;
        }
        ensure!(want.is_some() && shown == want, "hovering {what} at {b:?} showed {shown:?}, wanted {want:?}");
        tips.insert(what.into(), json!(shown));
        // Away from it, so the next hover starts a new tooltip.
        any.update(cx, |_, w, cx| {
            w.dispatch_event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: gpui::point(gpui::px(1.), gpui::px(1.)), pressed_button: None, modifiers: Default::default() }), cx);
            w.draw(cx).clear();
        })?;
        tick(cx, 100).await;
    }
    // A narrow pane: every side-by-side split above the agent pane gives it the share that makes
    // it 335 pt wide, and the footer keeps whole items from the front with "…" for the rest,
    // each drawn inside the row. A wide pane first (0.9 of each), where every item fits. Splits
    // that stack the pane keep their ratio, so its footer stays in view.
    let set_split = |split: &str, ratio: f64| -> Result<()> {
        let out = std::process::Command::new(&cli_path)
            .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "pane", "ratio", split, &ratio.to_string()]).output()?;
        ensure!(out.status.success(), "pane ratio {split} {ratio}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok(())
    };
    let restore: Vec<_> = window.update(cx, |c, _, _| c.splits_to(&agent_pane))?.into_iter().filter(|s| s.horizontal).collect();
    ensure!(!restore.is_empty(), "the agent pane has no side-by-side split above it to narrow");
    let mut sized = vec![];
    let mut narrow_crop = None;
    let mut narrow_share = 0.35;
    for step in 0..2 {
        let (share, other) = if step == 0 { (0.9, 0.1) } else { (narrow_share, 1. - narrow_share) };
        for s in &restore {
            set_split(&s.id, if s.first { share } else { other })?;
        }
        for _ in 0..50 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            if window.update(cx, |c, _, _| c.splits_to(&agent_pane).iter().filter(|s| s.horizontal).all(|s| (s.ratio - if s.first { share } else { other }).abs() < 0.01))? {
                break;
            }
        }
        // The panes animate to the new ratio; the widths are read once they stop.
        for _ in 0..30 {
            draw(window, None, cx)?;
            tick(cx, 50).await;
            if window.update(cx, |c, _, _| c.state_json()["grid_motion"]["moving"] != true)? {
                break;
            }
        }
        draw(window, None, cx)?;
        if share > 0.5 {
            draw(window, Some(output.join("client-footer-wide.png")), cx)?;
            let wide = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| p.leaf.id == agent_pane).map(|p| p.rect.w))?.unwrap_or(0.);
            let n = restore.len() as i32;
            let parent = f64::from(wide) / 0.9f64.powi(n);
            // Narrow enough that the directory, profile and billing cannot all fit, so the row must cut.
            if parent > 0. {
                narrow_share = (240. / parent).powf(1. / f64::from(n)).clamp(0.1, 0.9);
            }
        } else {
            // The narrow pane's bottom: the end of its composer and the whole footer row.
            let (pane_rect, context) = window.update(cx, |c, _, _| (c.scene().0.into_iter().find(|p| p.leaf.id == agent_pane).map(|p| p.rect), c.control_bounds(&agent_name, "context")))?;
            let pane_rect = pane_rect.ok_or_else(|| anyhow::anyhow!("the narrow agent pane {agent_pane} was not placed"))?;
            let any: gpui::AnyWindowHandle = window.into();
            let crop = any.update(cx, |_, w, cx| -> Result<[u32; 4]> {
                w.draw(cx).clear();
                let image = w.render_to_image()?;
                let scale = image.width() as f32 / f32::from(w.viewport_size().width);
                let bottom = pane_rect.y + pane_rect.h;
                let top = context.map_or(bottom - 60., |b| b.1 - 40.).max(pane_rect.y);
                let [x, y] = [(pane_rect.x - 8.).max(0.), top].map(|v| (v * scale) as u32);
                let [x1, y1] = [pane_rect.x + pane_rect.w + 8., bottom + 8.].map(|v| (v * scale) as u32);
                let (w, h) = (x1.min(image.width()) - x, y1.min(image.height()) - y);
                image::imageops::crop_imm(&image, x, y, w, h).to_image().save(output.join("client-footer-narrow.png"))?;
                Ok([x, y, w, h])
            })??;
            narrow_crop = Some(json!({"pane": [pane_rect.x, pane_rect.y, pane_rect.w, pane_rect.h], "pixels": crop}));
        }
        sized.push(window.update(cx, |c, _, _| c.footer_texts(&agent_name))?);
    }
    let (footer_wide, footer_narrow) = (sized[0].clone(), sized[1].clone());
    for s in &restore {
        set_split(&s.id, s.ratio)?;
    }
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.splits_to(&agent_pane).iter().filter(|s| s.horizontal).zip(&restore).all(|(now, was)| (now.ratio - was.ratio).abs() < 0.01))? {
            break;
        }
    }
    draw(window, None, cx)?;
    let more = "\u{2026}".to_owned();
    ensure!(!footer_wide.contains(&more) && !footer_wide.is_empty(), "the wide footer {footer_wide:?} is empty or cut");
    ensure!(footer_narrow.last() == Some(&more) && footer_narrow.len() - 1 < footer_wide.len() && footer_wide.starts_with(&footer_narrow[..footer_narrow.len() - 1]),
        "the narrow footer {footer_narrow:?} is not a shorter prefix of {footer_wide:?} with \u{2026}; narrow pane {narrow_crop:?}, share {narrow_share}, splits {restore:?}");
    let footer_report = json!({"items": footer_before, "raw_text": raw_text, "controls": controls, "model_before": before_set, "model_after": model_after,
        "menu_rows": {"opened": row_opened.1, "after_up": row_up}, "model_keyed": model_keyed, "tooltips": tips,
        "wide": {"items": footer_wide}, "narrow": {"items": footer_narrow, "shot": narrow_crop}});
    Ok((Run { connection, layouts, window, native, markers, output }, footer_report))
}

/// The pane's status dot and the space chip's marks follow `status_changed`.
async fn statuses(run: Run, agent_pane: String, agent_name: String, agent_rect: Rect, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, bool, bool, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    // Statuses: the pane's dot and the space chip's marks follow `status_changed`. A slow turn
    // shows `working`; a permission request shows `needs_you` with the agent's reason until the
    // CLI answers it; after that the pane is idle again.
    let status_name = |s: &Option<wheel_proto::PaneStatus>| s.as_ref().map(wheel_gpui::status::rank).unwrap_or("none").to_owned();
    let status_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.pane_status(&agent_pane));
    let at_rest = status_now(cx)?;
    ensure!(matches!(at_rest, Some(wheel_proto::PaneStatus::Idle | wheel_proto::PaneStatus::Done)), "the agent pane's status between turns is {at_rest:?}");
    type_line(&native, "work slowly 3", cx).await;
    let mut saw_working = false;
    let mut marks_while_working = (vec![], 0);
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let status = status_now(cx)?;
        if matches!(status, Some(wheel_proto::PaneStatus::Working { .. })) && !saw_working {
            saw_working = true;
            draw(window, None, cx)?;
            draw(window, Some(output.join("client-status-working.png")), cx)?;
            marks_while_working = window.update(cx, |c, _, _| c.space_marks())?;
        }
        let (state, rows) = rows(cx)?;
        if saw_working && state == "ready" && rows.iter().all(|r| !r.open) && !matches!(status, Some(wheel_proto::PaneStatus::Working { .. })) {
            break;
        }
    }
    let last_status = status_now(cx)?;
    ensure!(saw_working, "the pane never showed `working` during the slow turn: {last_status:?}");
    ensure!(marks_while_working.0.first() == Some(&"working"), "the space chip's marks while working: {marks_while_working:?}");
    type_line(&native, "permission", cx).await;
    let mut needs_you = None;
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if let Some(s @ wheel_proto::PaneStatus::NeedsYou { .. }) = status_now(cx)? {
            needs_you = Some(s);
            break;
        }
    }
    let last_status = status_now(cx)?;
    let needs_you = needs_you.ok_or_else(|| anyhow::anyhow!("the permission turn never showed `needs_you`: {last_status:?}"))?;
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-status-needs-you.png")), cx)?;
    let marks_needing = window.update(cx, |c, _, _| c.space_marks())?;
    ensure!(marks_needing.0.first() == Some(&"needs_you"), "the space chip's marks while a permission waits: {marks_needing:?}");
    // The card this request draws above the composer leaves when the CLI answers it (wheel-ynjo.10.2).
    let card_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.perm_card_json(&agent_pane));
    let card_before_cli = !card_now(cx)?.is_null();
    // In this short pane the card's lines scroll and its buttons stay inside the pane.
    let short_card = card_now(cx)?;
    let short_allow = short_card["buttons"].as_array().and_then(|b| b.iter().find(|b| b["prominent"] == true)).and_then(|b| b["id"].as_str()).unwrap_or_default().to_owned();
    let short_button = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("perm:{short_allow}")))?;
    let pane_bottom = agent_rect.y + agent_rect.h;
    // The card clips what it cannot fit, so the button must lie inside the card as drawn too.
    let short_frame = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "perm-card"))?;
    let buttons_inside_short_pane = matches!((short_button, short_frame), (Some(b), Some(f)) if b.1 >= f.1 && b.1 + b.3 <= f.1 + f.3 && f.1 + f.3 <= pane_bottom);
    ensure!(buttons_inside_short_pane, "the card's Allow button {short_button:?} is not inside the card {short_frame:?} and the agent pane (bottom {pane_bottom}): {short_card}");
    let answered = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "perm", "answer", &agent_pane, "deny"])
        .output()?;
    ensure!(answered.status.success(), "perm answer failed: {}{}", String::from_utf8_lossy(&answered.stdout), String::from_utf8_lossy(&answered.stderr));
    let mut after_answer = None;
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let status = status_now(cx)?;
        let (state, rows) = rows(cx)?;
        if !matches!(status, Some(wheel_proto::PaneStatus::NeedsYou { .. } | wheel_proto::PaneStatus::Working { .. })) && state == "ready" && rows.iter().all(|r| !r.open) {
            after_answer = status;
            break;
        }
    }
    ensure!(matches!(after_answer, Some(wheel_proto::PaneStatus::Idle | wheel_proto::PaneStatus::Done)), "the pane after the answer is {after_answer:?}");
    draw(window, None, cx)?;
    let card_after_cli = card_now(cx)?;
    let card_control_after_cli = window.update(cx, |c, _, _| c.perm_buttons_drawn(&agent_name) > 0)?;
    let resolved_from_cli = card_before_cli && card_after_cli.is_null() && !card_control_after_cli;
    ensure!(resolved_from_cli, "the CLI's answer left the card: before {card_before_cli}, after {card_after_cli}, control drawn {card_control_after_cli}");
    let status_report = json!({"at_rest": status_name(&at_rest), "saw_working": saw_working, "marks_while_working": marks_while_working,
        "needs_you": wheel_gpui::status::label(&needs_you), "marks_needing": marks_needing, "after_answer": status_name(&after_answer),
        "dots_setting": window.update(cx, |c, _, _| c.status_dots.iter().copied().collect::<Vec<_>>())?});
    Ok((Run { connection, layouts, window, native, markers, output }, buttons_inside_short_pane, resolved_from_cli, status_report))
}

/// Permission and question cards: Return allows, a click on each first answer answers.
async fn perm_cards(run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Vec<wheel_gpui::layout::SplitStep>, Value, bool, String, Value, usize, Vec<String>, String)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    let card_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.perm_card_json(&agent_pane));
    // Permission and question cards (wheel-ynjo.10.2): a described permission draws its card
    // above the composer and Return from the empty composer allows it; a question draws one
    // button per answer and a click on the first answers it.
    let replies_since = |rows: &[wheel_gpui::transcript::Row], from: usize| rows.iter().skip(from).filter_map(|r| match &r.kind { Kind::Reply(x) => Some(x.clone()), _ => None }).collect::<Vec<_>>().join("\n");
    // The cards are taller than the fixture's agent pane: every split above the pane gives it 0.9
    // of its room until the question is answered, then takes its ratio back.
    let set_ratio = |split: &str, ratio: f64| -> Result<()> {
        let out = std::process::Command::new(&cli_path)
            .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "pane", "ratio", split, &ratio.to_string()]).output()?;
        ensure!(out.status.success(), "pane ratio {split} {ratio}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok(())
    };
    let splits_above = window.update(cx, |c, _, _| c.splits_to(&agent_pane))?;
    for s in &splits_above {
        set_ratio(&s.id, if s.first { 0.9 } else { 0.1 })?;
    }
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.splits_to(&agent_pane).iter().all(|s| (s.ratio - if s.first { 0.9 } else { 0.1 }).abs() < 0.01))? {
            break;
        }
    }
    let rows_before_perm = rows(cx)?.1.len();
    type_line(&native, "permission described", cx).await;
    let mut perm_card = Value::Null;
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        perm_card = card_now(cx)?;
        // The request names tool call call-1, whose row the agent sent first: the card draws it.
        if !perm_card.is_null() && !perm_card["tool"].is_null() {
            break;
        }
    }
    ensure!(!perm_card.is_null(), "the described permission drew no card");
    ensure!(perm_card["tool_call"] == "call-1", "the card names no tool call call-1: {perm_card}");
    let tool = &perm_card["tool"];
    ensure!(tool["glyph"] == "›_" && tool["action"] == "Run a command" && tool["content"].as_array().is_some(),
        "the card drew no Bash tool line for call-1: {perm_card}");
    draw(window, None, cx)?;
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&agent_name, "perm-tool"))?.is_some(), "the card's tool line drew nowhere: {perm_card}");
    // The card is drawn exactly as tall as `perms::height` says, so the transcript gives up that much.
    // Control `perm-card` spans the box inside the card's border.
    let drawn_h = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "perm-card"))?.map(|b| b.3);
    let want_h = perm_card["height"].as_f64().unwrap_or_default() as f32 - wheel_gpui::perms::MARGIN - 2. * wheel_gpui::perms::BORDER;
    ensure!(drawn_h.is_some_and(|h| (h - want_h).abs() < 0.5), "the card drew {drawn_h:?} pt tall, perms::height says {want_h}: {perm_card}");
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-perm-card.png")), cx)?;
    let allow_id = perm_card["buttons"].as_array().and_then(|b| b.iter().find(|b| b["prominent"] == true)).and_then(|b| b["id"].as_str()).unwrap_or_default().to_owned();
    let card_shown = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("perm:{allow_id}")))?.is_some();
    ensure!(card_shown, "the card drew no Allow button: {perm_card}");
    ensure!(window.update(cx, |c, _, _| c.focus.current.clone())?.as_deref() == Some(agent_pane.as_str()), "the agent pane lost the keyboard before Return");
    native.call(json!({"op":"post_key","text":"\r","code":36}));
    let mut answered_by_key = String::new();
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let (state, rows) = rows(cx)?;
        let text = replies_since(&rows, rows_before_perm);
        if card_now(cx)?.is_null() && text.contains("permission: allow") && state == "ready" {
            answered_by_key = "allow".into();
            break;
        }
        if text.contains("permission: deny") {
            answered_by_key = "deny".into();
            break;
        }
    }
    ensure!(answered_by_key == "allow", "Return on the card answered {answered_by_key:?}: {}", replies_since(&rows(cx)?.1, rows_before_perm));
    let rows_before_question = rows(cx)?.1.len();
    type_line(&native, "question", cx).await;
    let mut question_card = Value::Null;
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        question_card = card_now(cx)?;
        if question_card["question"] == true {
            break;
        }
    }
    ensure!(question_card["question"] == true, "the question drew no question card: {question_card}");
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-perm-question.png")), cx)?;
    let question_options = question_card["answers"].as_array().map_or(0, Vec::len);
    let first_answer = question_card["answers"][0]["id"].as_str().unwrap_or_default().to_owned();
    let answer_at = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("perm:{first_answer}")))?.ok_or_else(|| anyhow::anyhow!("the question's first answer was not drawn: {question_card}"))?;
    press(&native, answer_at);
    // The fake agent asks two questions, Color then Size: each card's first answer is clicked.
    let mut clicked = vec![question_card["id"].as_str().unwrap_or_default().to_owned()];
    let mut question_answer = String::new();
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let card = card_now(cx)?;
        if let Some(id) = card["id"].as_str().filter(|id| !clicked.iter().any(|c| c == id)) {
            draw(window, None, cx)?;
            let first = card["answers"][0]["id"].as_str().unwrap_or_default().to_owned();
            if let Some(at) = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("perm:{first}")))? {
                clicked.push(id.to_owned());
                press(&native, at);
            }
        }
        let (state, rows) = rows(cx)?;
        let text = replies_since(&rows, rows_before_question);
        if let Some(at) = text.find("question: ") && card.is_null() && state == "ready" {
            question_answer = text[at + 10..].lines().next().unwrap_or_default().to_owned();
            break;
        }
    }
    ensure!(question_answer == r#"allow answers={"Which color?":"Red","Which size?":"Small"}"#, "clicks on each question's first answer gave {question_answer:?}: cards clicked {clicked:?}, card now {}, presses {:?}, replies {:?}",
        card_now(cx)?, window.update(cx, |c, _, _| c.presses.clone())?, replies_since(&rows(cx)?.1, rows_before_question));
    Ok((Run { connection, layouts, window, native, markers, output }, splits_above, perm_card, card_shown, answered_by_key, question_card, question_options, clicked, question_answer))
}

/// The Racks agent chat (wheel-grl9.3.2): the request card sits above the composer with the
/// status line over it and no round button beside the draft; Command-Delete denies and
/// Command-Return allows from the empty composer, and Command-period stops a running turn.
async fn racks_keys(run: Run, agent_pane: String, agent_name: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    let replies_since = |rows: &[wheel_gpui::transcript::Row], from: usize| rows.iter().skip(from).filter_map(|r| match &r.kind { Kind::Reply(x) => Some(x.clone()), _ => None }).collect::<Vec<_>>().join("\n");
    let card_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.perm_card_json(&agent_pane));
    let bounds = |name: &str, cx: &mut AsyncApp| window.update(cx, |c, _, _| c.control_bounds(&agent_name, name));
    window.update(cx, |c, _, cx| {
        c.set_draft(&agent_name, String::new());
        cx.notify();
    })?;
    // Ask, then answer with `key`; the reply names the answer the fake agent got.
    let mut ask = async |key: Value, cx: &mut AsyncApp| -> Result<(String, Value)> {
        let from = rows(cx)?.1.len();
        draw(window, None, cx)?;
        let mic_before = bounds("dictate", cx)?;
        type_line(&native, "permission described", cx).await;
        let mut card = Value::Null;
        for _ in 0..300 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            card = card_now(cx)?;
            if !card.is_null() && !card["tool"].is_null() {
                break;
            }
        }
        ensure!(!card.is_null(), "the permission drew no card");
        draw(window, None, cx)?;
        let (perm, composer, status) = (bounds("perm-card", cx)?, bounds("composer", cx)?, bounds("status", cx)?);
        let round = ["stop", "send", "voice"].iter().map(|n| bounds(n, cx)).collect::<Result<Vec<_>>>()?;
        let mic = bounds("dictate", cx)?;
        let place = json!({"card": perm.map(|b| [b.1, b.3]), "composer_top": composer.map(|b| b.1), "status_top": status.map(|b| b.1), "round_button_drawn": round.iter().any(Option::is_some),
            "mic_x_before": mic_before.map(|b| b.0), "mic_x": mic.map(|b| b.0)});
        ensure!(perm.zip(composer).is_some_and(|(p, c)| p.1 + p.3 <= c.1 + 0.5), "the card is not above the composer: {place}");
        ensure!(status.zip(perm).is_some_and(|(s, p)| s.1 < p.1), "the status line is not over the card: {place}");
        ensure!(round.iter().all(Option::is_none), "the round button shows while the request waits: {place}");
        // The composer's row moves up over the card, but the mic keeps its x: the round button's slot stays.
        ensure!(mic.zip(mic_before).is_some_and(|(m, b)| (m.0 - b.0).abs() < 0.5 && (m.2 - b.2).abs() < 0.5), "the mic moved when the card came: {place}");
        draw(window, Some(output.join("racks-chat-request.png")), cx)?;
        native.call(key);
        for _ in 0..300 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            let (state, rows) = rows(cx)?;
            let text = replies_since(&rows, from);
            for answer in ["allow", "deny"] {
                if card_now(cx)?.is_null() && text.contains(&format!("permission: {answer}")) && state == "ready" {
                    return Ok((answer.to_owned(), place));
                }
            }
        }
        Ok((format!("none: {}", replies_since(&rows(cx)?.1, from)), place))
    };
    let (by_cmd_delete, place) = ask(json!({"op":"post_key","text":"\u{7f}","code":51,"command":true}), cx).await?;
    ensure!(by_cmd_delete == "deny", "⌘⌫ on the card answered {by_cmd_delete:?}");
    let (by_cmd_return, _) = ask(json!({"op":"post_key","text":"\r","code":36,"command":true}), cx).await?;
    ensure!(by_cmd_return == "allow", "⌘⏎ on the card answered {by_cmd_return:?}");
    // ⌘. stops a running turn.
    type_line(&native, "work slowly 20", cx).await;
    let busy = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).is_some_and(|t| t.busy()));
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if busy(cx)? {
            break;
        }
    }
    ensure!(busy(cx)?, "work slowly 20 never started a turn");
    draw(window, None, cx)?;
    draw(window, Some(output.join("racks-chat-working.png")), cx)?;
    native.call(json!({"op":"post_key","text":".","code":47,"command":true}));
    let mut stopped = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if !busy(cx)? {
            stopped = true;
            break;
        }
    }
    let stop_press = window.update(cx, |c, _, _| c.presses.iter().any(|p| p == &format!("stop {agent_name}")))?;
    ensure!(stopped && stop_press, "⌘. left the turn running: stopped {stopped}, stop pressed {stop_press}");
    let report = json!({"place": place, "cmd_delete": by_cmd_delete, "cmd_return": by_cmd_return, "cmd_period_stopped": stopped});
    Ok((Run { connection, layouts, window, native, markers, output }, report))
}

/// The composer's command list, the queue and its actions, Control-Return and Esc.
async fn composer_and_queue(run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Vec<String>, String, Value, String, String, [String; 6], bool, bool, bool, bool, bool, bool)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    // The composer (wheel-ynjo.10.4.1): `/` lists the fake agent's commands (its `slash_commands`),
    // the arrows with Return, Tab and a click each pick one, and Esc shuts the list. Messages sent
    // during a slow turn show queued with their actions; Edit, Clear queue and Send now pressed
    // with the pointer, and Control-Return, change what wheeld holds.
    let pane_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()].clone());
    let key = |native: &Native, text: &str, code: u16| {
        native.call(json!({"op":"post_key","text":text,"code":code}));
    };
    let draft_now = |cx: &mut AsyncApp| -> Result<String> { Ok(pane_now(cx)?["draft"].as_str().unwrap_or_default().to_owned()) };
    ensure!(draft_now(cx)?.is_empty(), "the composer holds {:?} before the command list check", draft_now(cx)?);
    type_text(&native, "/", cx).await;
    draw(window, None, cx)?;
    let first_list = pane_now(cx)?["composer"].clone();
    let commands_listed: Vec<String> = serde_json::from_value(first_list["listed"].clone()).unwrap_or_default();
    ensure!(commands_listed == ["clear", "compact", "review"], "a `/` draft listed {commands_listed:?}: composer {first_list}, draft {:?}", draft_now(cx)?);
    draw(window, Some(output.join("client-composer-commands.png")), cx)?;
    let list_rows_drawn = ["clear", "compact", "review"].iter().all(|n| window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("command:{n}"))).ok().flatten().is_some());
    ensure!(list_rows_drawn, "the list drew no row for each command: controls {:?}", window.update(cx, |c, _, _| c.control_bounds(&agent_name, "command-list"))?);
    key(&native, "\u{f701}", 125);
    tick(cx, 50).await;
    key(&native, "\u{f701}", 125);
    tick(cx, 100).await;
    let highlighted = pane_now(cx)?["composer"]["highlighted"].clone();
    key(&native, "\r", 36);
    tick(cx, 200).await;
    let by_arrows = draft_now(cx)?;
    ensure!(highlighted == 2 && by_arrows == "/review ", "Down Down Return: highlight {highlighted}, draft {by_arrows:?}");
    erase(&native, by_arrows.chars().count(), cx).await;
    type_text(&native, "/co", cx).await;
    let co_listed = pane_now(cx)?["composer"]["listed"].clone();
    key(&native, "\t", 48);
    tick(cx, 200).await;
    let by_tab = draft_now(cx)?;
    ensure!(co_listed[0] == "compact" && by_tab == "/compact ", "`/co` listed {co_listed} and Tab left {by_tab:?}");
    erase(&native, by_tab.chars().count(), cx).await;
    type_text(&native, "/", cx).await;
    draw(window, None, cx)?;
    let clear_row = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "command:clear"))?.ok_or_else(|| anyhow::anyhow!("no clear row drawn"))?;
    press(&native, clear_row);
    tick(cx, 200).await;
    let by_click = draft_now(cx)?;
    ensure!(by_click == "/clear ", "a click on the clear row left {by_click:?}");
    erase(&native, by_click.chars().count() - 1, cx).await;
    key(&native, "\u{1b}", 53);
    tick(cx, 200).await;
    let shut = pane_now(cx)?;
    ensure!(shut["draft"] == "/" && shut["composer"]["listed"] == json!([]), "Esc on the open list: {}", shut["composer"]);
    erase(&native, 1, cx).await;
    // The composer is a text input: the caret moves with the arrows and typing goes where it is, and
    // Command-A selects the whole draft so the next character replaces it.
    type_text(&native, "ab", cx).await;
    native.call(json!({"op":"post_key","text":"\u{f702}","code":123,"function":true}));
    tick(cx, 100).await;
    type_text(&native, "X", cx).await;
    ensure!(draft_now(cx)? == "aXb", "`ab`, Left, `X` left the draft {:?}", draft_now(cx)?);
    native.call(json!({"op":"post_key","text":"a","code":0,"command":true}));
    tick(cx, 100).await;
    type_text(&native, "Z", cx).await;
    ensure!(draft_now(cx)? == "Z", "Command-A then `Z` left the draft {:?}", draft_now(cx)?);
    erase(&native, 1, cx).await;
    ensure!(draft_now(cx)?.is_empty(), "the composer holds {:?} after the editing check", draft_now(cx)?);
    // Shift-Return starts a new line, and the box grows a line at a time up to ten, then holds
    // its height while the text scrolls.
    let box_h = |cx: &mut AsyncApp| -> Result<f32> {
        draw(window, None, cx)?;
        Ok(window.update(cx, |c, _, _| c.control_bounds(&agent_name, "composer"))?.ok_or_else(|| anyhow::anyhow!("no composer drawn"))?.3)
    };
    let shift_return = |native: &Native| native.call(json!({"op":"post_key","text":"\r","code":36,"shift":true}));
    let one_line = box_h(cx)?;
    type_text(&native, "one", cx).await;
    shift_return(&native);
    tick(cx, 100).await;
    type_text(&native, "two", cx).await;
    let two_lines = box_h(cx)?;
    ensure!(draft_now(cx)? == "one\ntwo", "Shift-Return left the draft {:?}", draft_now(cx)?);
    ensure!(two_lines > one_line, "two lines left the composer {two_lines} tall, one line {one_line}");
    for _ in 0..12 {
        shift_return(&native);
        tick(cx, 30).await;
    }
    tick(cx, 100).await;
    let capped = box_h(cx)?;
    shift_return(&native);
    tick(cx, 100).await;
    ensure!(box_h(cx)? == capped && capped > two_lines, "fourteen lines: {capped}, fifteen: {}, two: {two_lines}", box_h(cx)?);
    draw(window, Some(output.join("client-composer-lines.png")), cx)?;
    println!("composer heights: one line {one_line}, two lines {two_lines}, fourteen lines {capped}");
    erase(&native, draft_now(cx)?.chars().count(), cx).await;
    ensure!(box_h(cx)? == one_line, "the emptied composer is {} tall, one line {one_line}", box_h(cx)?);
    // The queue: a slow turn runs while two messages wait behind it.
    let queued_now = |cx: &mut AsyncApp| -> Result<Vec<u64>> { Ok(serde_json::from_value(pane_now(cx)?["composer"]["queued"].clone()).unwrap_or_default()) };
    // Scrolled to the first row, the column stops following; sending takes it back to its end and
    // it follows again, so the queue lines under the new messages draw.
    window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, 0);
        cx.notify();
    })?;
    draw(window, None, cx)?;
    let before_send = window.update(cx, |c, _, _| c.column_scroll(&agent_name))?;
    ensure!(before_send.is_some_and(|(top, _, following)| top == 0 && !following), "revealing the first row left the column at {before_send:?}");
    type_line(&native, "work slowly 20", cx).await;
    draw(window, None, cx)?;
    let after_send = window.update(cx, |c, _, _| c.column_scroll(&agent_name))?;
    let rows_after_send = rows(cx)?.1.len();
    ensure!(after_send.is_some_and(|(top, _, following)| top >= rows_after_send && following), "a sent message left the column away from its end: before {before_send:?}, after {after_send:?} of {rows_after_send} rows");
    let mut slow_busy = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.0 == "busy" {
            slow_busy = true;
            break;
        }
    }
    ensure!(slow_busy, "the slow turn never ran: state {:?}", rows(cx)?.0);
    type_line(&native, "queued one", cx).await;
    tick(cx, 100).await;
    type_line(&native, "queued two", cx).await;
    let mut waiting = vec![];
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        waiting = queued_now(cx)?;
        if waiting.len() == 2 {
            break;
        }
    }
    ensure!(waiting.len() == 2, "two messages sent during the slow turn left the queue {waiting:?}: state {:?}", rows(cx)?.0);
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-composer-queued.png")), cx)?;
    let (q1, q2) = (waiting[0], waiting[1]);
    let queue_ids = [format!("queue:now:{q1}"), format!("queue:edit:{q1}"), format!("queue:remove:{q1}"), "queue:clear".to_owned(), format!("queue:now:{q2}"), format!("queue:edit:{q2}")];
    let queue_drawn: Vec<bool> = queue_ids.iter().map(|id| window.update(cx, |c, _, _| c.control_bounds(&agent_name, id)).ok().flatten().is_some()).collect();
    ensure!(queue_drawn.iter().all(|d| *d), "the queued rows' actions {queue_ids:?} drawn: {queue_drawn:?}");
    let edit_at = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("queue:edit:{q2}")))?.unwrap_or_default();
    press(&native, edit_at);
    let mut took_back = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if draft_now(cx)? == "queued two" && queued_now(cx)? == [q1] {
            took_back = true;
            break;
        }
    }
    ensure!(took_back, "Edit on the second queued message: draft {:?}, queue {:?}, presses {:?}", draft_now(cx)?, queued_now(cx)?, window.update(cx, |c, _, _| c.presses.clone())?);
    erase(&native, "queued two".len(), cx).await;
    type_line(&native, "queued three", cx).await;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if queued_now(cx)?.len() == 2 {
            break;
        }
    }
    draw(window, None, cx)?;
    let clear_at = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "queue:clear"))?.ok_or_else(|| anyhow::anyhow!("no Clear queue with two queued: {:?}", queued_now(cx)))?;
    press(&native, clear_at);
    let mut cleared_queue = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if queued_now(cx)?.is_empty() && !rows(cx)?.1.iter().any(|r| matches!(&r.kind, Kind::User { text, .. } if text.starts_with("queued "))) {
            cleared_queue = true;
            break;
        }
    }
    let agent_read = || -> Result<String> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "read", &agent_pane]).output()?;
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    };
    let read_after_clear = agent_read()?;
    ensure!(cleared_queue && !read_after_clear.contains("(queued)"), "Clear queue: queue {:?}, wheeld's transcript still queues: {}", queued_now(cx)?, read_after_clear.lines().filter(|l| l.contains("(queued)")).collect::<Vec<_>>().join(" | "));
    type_line(&native, "send me now", cx).await;
    let mut now_turn = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if let [t] = queued_now(cx)?[..] {
            now_turn = Some(t);
            break;
        }
    }
    let now_turn = now_turn.ok_or_else(|| anyhow::anyhow!("`send me now` was never queued: state {:?}", rows(cx).map(|r| r.0)))?;
    draw(window, None, cx)?;
    let now_at = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("queue:now:{now_turn}")))?.ok_or_else(|| anyhow::anyhow!("no Send now on turn {now_turn}"))?;
    press(&native, now_at);
    let mut queued_then_sent = false;
    let mut saw_sending = false;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        saw_sending |= pane_now(cx)?["composer"]["sending_now"].as_array().is_some_and(|s| !s.is_empty());
        if rows(cx)?.1.iter().any(|r| matches!(&r.kind, Kind::User { text, queued: false } if text == "send me now")) {
            queued_then_sent = true;
            break;
        }
    }
    let read_after_now = agent_read()?;
    ensure!(queued_then_sent && read_after_now.contains("> send me now") && !read_after_now.contains("> send me now (queued)"),
        "Send now on turn {now_turn}: ran {queued_then_sent}, wheeld's transcript tail: {}", read_after_now.lines().rev().take(6).collect::<Vec<_>>().join(" | "));
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.0 == "ready" {
            break;
        }
    }
    // Control-Return while a turn runs sends the draft to go first.
    type_line(&native, "work slowly 20", cx).await;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.0 == "busy" {
            break;
        }
    }
    type_text(&native, "urgent", cx).await;
    native.call(json!({"op":"post_key","text":"\r","code":36,"control":true}));
    let mut control_return_ran = false;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.1.iter().any(|r| matches!(&r.kind, Kind::User { text, queued: false } if text == "urgent")) {
            control_return_ran = true;
            break;
        }
    }
    ensure!(control_return_ran, "Control-Return during the slow turn: draft {:?}, queue {:?}, state {:?}", draft_now(cx)?, queued_now(cx)?, rows(cx)?.0);
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.0 == "ready" {
            break;
        }
    }
    // Esc with text in the box still stops a running turn, and the text stays.
    type_line(&native, "work slowly 20", cx).await;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.0 == "busy" {
            break;
        }
    }
    type_text(&native, "abc", cx).await;
    key(&native, "\u{1b}", 53);
    let mut esc_stopped = false;
    for _ in 0..80 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.0 == "ready" {
            esc_stopped = true;
            break;
        }
    }
    let kept = draft_now(cx)?;
    ensure!(esc_stopped && kept == "abc", "Esc with `abc` typed during a slow turn: stopped {esc_stopped}, state {:?}, draft {kept:?}", rows(cx)?.0);
    erase(&native, 3, cx).await;
    // Control-C and the stop button at the composer's end stop a running turn too, and the draft
    // stays. The button's slot is empty while no turn runs.
    let idle_stop = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "stop"))?;
    ensure!(idle_stop.is_none(), "the stop button drew with no turn running: {idle_stop:?}");
    for (how, typed) in [("control-c", "def"), ("button", "ghi")] {
        type_line(&native, "work slowly 20", cx).await;
        for _ in 0..100 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            if rows(cx)?.0 == "busy" {
                break;
            }
        }
        type_text(&native, typed, cx).await;
        if how == "control-c" {
            native.call(json!({"op":"post_key","text":"c","code":8,"control":true}));
        } else {
            draw(window, Some(output.join("client-composer-stop.png")), cx)?;
            let button = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "stop"))?.ok_or_else(|| anyhow::anyhow!("no stop button drawn during the slow turn"))?;
            press(&native, button);
        }
        let mut stopped = false;
        for _ in 0..80 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            if rows(cx)?.0 == "ready" {
                stopped = true;
                break;
            }
        }
        let kept = draft_now(cx)?;
        ensure!(stopped && kept == typed, "{how} with `{typed}` typed during a slow turn: stopped {stopped}, state {:?}, draft {kept:?}", rows(cx)?.0);
        println!("stop by {how}: stopped, draft kept {kept:?}");
        erase(&native, typed.len(), cx).await;
    }
    Ok((Run { connection, layouts, window, native, markers, output }, commands_listed, by_arrows, co_listed, by_tab, by_click, queue_ids, took_back, cleared_queue, queued_then_sent, saw_sending, control_return_ran, esc_stopped))
}

/// Where the speech models are for the dictation and voice steps (`WHEEL_CHECK_SPEECH_MODELS`, laid
/// out as `crate::speech_models` keeps them), or None when the run has none: those steps then
/// check only the prompts that ask for them.
fn check_models() -> Option<PathBuf> {
    std::env::var_os("WHEEL_CHECK_SPEECH_MODELS").map(PathBuf::from).filter(|p| wheel_gpui::speech_models::PARAKEET.on_disk(p) && wheel_gpui::speech_models::VOICE_ONLY.iter().all(|m| m.on_disk(p)))
}

/// The folder `WHEEL_CHECK_SPEECH_MODELS` names, when it holds what dictation runs.
fn dictation_models() -> Option<PathBuf> {
    std::env::var_os("WHEEL_CHECK_SPEECH_MODELS").map(PathBuf::from).filter(|p| wheel_gpui::speech_models::PARAKEET.on_disk(p) && wheel_gpui::speech_models::SILERO_VAD.on_disk(p))
}

/// A `say` clip of `words`, 16 kHz, standing in for the microphone.
fn spoken_clip(path: &std::path::Path, words: &str) -> Result<()> {
    let said = std::process::Command::new("/usr/bin/say").arg("-o").arg(path).args(["--data-format=LEI16@16000", words]).status()?;
    ensure!(said.success() && path.exists(), "say wrote no clip");
    Ok(())
}

/// Removes a step's scratch folder and the stand-ins it set, whether the step passes or fails.
struct SpeechCleanup(PathBuf);
impl Drop for SpeechCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        // SAFETY: speech reads these on this thread, when a press asks it to.
        unsafe {
            for var in ["WHEEL_SPEECH_MODELS", "WHEEL_DICTATION_FILE", "WHEEL_VOICE_FILE", "WHEEL_VOICE_SILENT"] {
                std::env::remove_var(var);
            }
        }
    }
}

/// Settings › Speech (wheel-7w13), in a scratch speech folder: every model listed with its size,
/// source and folder; picking a model on disk makes it the choice and saves it; picking one that is
/// not offers its download and Cancel withdraws it; Remove frees a model's folder; Silero VAD
/// downloads for real (0.6 MB, hash-checked) and lands on disk. The speech-to-text models stand in
/// as sparse files of their catalogue sizes, so no 600 MB download runs.
async fn speech_settings(run: Run, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    use wheel_gpui::speech::{self, Cmd};
    use wheel_gpui::speech_models::{self, PARAKEET, PARAKEET_V2, SILERO_VAD, SMART_TURN};
    let Run { connection, layouts, window, native, markers, output } = run;
    let dir = std::env::temp_dir().join(format!("wheel-gpui-speech-settings-{}", std::process::id()));
    let root = dir.join("models");
    std::fs::create_dir_all(&root)?;
    let _cleanup = SpeechCleanup(dir.clone());
    // SAFETY: as in SpeechCleanup.
    unsafe { std::env::set_var("WHEEL_SPEECH_MODELS", &root) };
    let state = |cx: &mut AsyncApp| -> Result<Value> { Ok(window.update(cx, |c, _, _| c.state_json()["speech_models"].clone())?) };
    async fn until(window: ClientWindow, cx: &mut AsyncApp, done: impl Fn(&Value) -> bool) -> Result<Value> {
        let mut last = Value::Null;
        for _ in 0..200 {
            draw(window, None, cx)?;
            last = window.update(cx, |c, _, _| c.state_json()["speech_models"].clone())?;
            if done(&last) {
                break;
            }
            tick(cx, 50).await;
        }
        Ok(last)
    }
    let chosen_before = state(cx)?["chosen"].clone();
    window.update(cx, |c, _, _| {
        c.open_settings();
        c.settings_tab(wheel_gpui::settings::Tab::General);
    })?;
    draw_settings(window, Some(output.join("settings-general.png")), cx)?;
    window.update(cx, |c, _, _| c.settings_tab(wheel_gpui::settings::Tab::Speech))?;
    draw_settings(window, Some(output.join("settings-speech-empty.png")), cx)?;
    let listed = state(cx)?;
    let models = listed["models"].as_array().cloned().unwrap_or_default();
    ensure!(models.len() == 4 && models.iter().all(|m| m["on_disk"] == false), "Settings › Speech listed {listed}");
    for (m, want) in models.iter().zip([PARAKEET, PARAKEET_V2, SILERO_VAD, SMART_TURN]) {
        ensure!(m["name"] == want.name && m["size"] == want.size().as_str() && m["source"] == want.source && m["dir"] == want.dir(&root).to_string_lossy().as_ref(), "a row names {m}, not {}", want.described());
    }
    // v2 on disk: picking it makes it the choice, kept in the speech folder.
    for file in PARAKEET_V2.files {
        std::fs::create_dir_all(PARAKEET_V2.dir(&root))?;
        std::fs::File::create(PARAKEET_V2.path(&root, file.name))?.set_len(file.bytes)?;
    }
    if chosen_before == PARAKEET_V2.folder {
        speech::send(Cmd::ModelChoose(PARAKEET.folder));
    }
    speech::send(Cmd::ModelChoose(PARAKEET_V2.folder));
    let chose = until(window, cx, |s| s["chosen"] == PARAKEET_V2.folder).await?;
    ensure!(chose["chosen"] == PARAKEET_V2.folder && speech_models::chosen(&root) == PARAKEET_V2, "picking v2 on disk did not choose it: {chose}");
    draw_settings(window, Some(output.join("settings-speech-v2.png")), cx)?;
    // v3 is not on disk: picking it offers its download and keeps v2; Cancel withdraws the offer.
    speech::send(Cmd::ModelChoose(PARAKEET.folder));
    let offered = until(window, cx, |s| s["offered"] == PARAKEET.folder).await?;
    ensure!(offered["offered"] == PARAKEET.folder && offered["chosen"] == PARAKEET_V2.folder, "picking v3 off disk offered nothing: {offered}");
    draw_settings(window, Some(output.join("settings-speech-offer.png")), cx)?;
    speech::send(Cmd::ModelCancel);
    let withdrawn = until(window, cx, |s| s["offered"].is_null()).await?;
    ensure!(withdrawn["offered"].is_null() && withdrawn["chosen"] == PARAKEET_V2.folder, "Cancel left {withdrawn}");
    // Silero VAD downloads, hash-checked, into the scratch folder.
    speech::send(Cmd::ModelDownload(SILERO_VAD.folder));
    let vad = until(window, cx, |s| s["downloading"].is_null() && s["models"][2]["on_disk"] == true).await?;
    ensure!(vad["models"][2]["on_disk"] == true && vad["problem"].is_null() && SILERO_VAD.on_disk(&root), "Silero VAD did not land: {vad}");
    draw_settings(window, Some(output.join("settings-speech-downloaded.png")), cx)?;
    // Remove frees the folder.
    speech::send(Cmd::ModelRemove(SILERO_VAD.folder));
    let removed = until(window, cx, |s| s["models"][2]["on_disk"] == false).await?;
    ensure!(!SILERO_VAD.dir(&root).exists() && removed["problem"].is_null(), "Remove left {}: {removed}", SILERO_VAD.dir(&root).display());
    // The choice of the app outside the check comes back.
    let back = if chosen_before == PARAKEET_V2.folder { PARAKEET_V2 } else { PARAKEET };
    speech::send(Cmd::ModelChoose(back.folder));
    until(window, cx, |s| s["chosen"] == back.folder || s["offered"] == back.folder).await?;
    speech::send(Cmd::ModelCancel);
    // Settings opens on the tab it closed on; leave it on General, where this step found it.
    window.update(cx, |c, _, _| { c.settings_tab(wheel_gpui::settings::Tab::General); c.close_settings(); })?;
    let report = json!({"listed": models.len(), "chose": chose["chosen"], "offered": offered["offered"], "downloaded": vad["models"][2]["on_disk"], "removed": !SILERO_VAD.dir(&root).exists()});
    Ok((Run { connection, layouts, window, native, markers, output }, report))
}

/// Dictation (wheel-e1xk.2): with no model on the Mac the microphone shows what the download
/// fetches, with Download and Cancel, and Cancel closes it. With the model, a press records, a
/// second press transcribes with Parakeet, and the text goes into the draft. A spoken clip (`say`)
/// stands in for the microphone through `WHEEL_DICTATION_FILE`; the presses are real mouse events.
/// The dictate chord going down, or coming up, as the window hears a hardware key.
fn talk_chord(window: ClientWindow, down: bool, cx: &mut AsyncApp) -> Result<()> {
    let keystroke = wheel_gpui::keymap::KeyChord::parse("cmd+e").unwrap().keystroke();
    let any: gpui::AnyWindowHandle = window.into();
    any.update(cx, |_, w, cx| {
        let event = if down {
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false })
        } else {
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke })
        };
        w.dispatch_event(event, cx);
    })?;
    Ok(())
}

async fn dictation(run: Run, agent_name: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let state = |cx: &mut AsyncApp| -> Result<Value> { Ok(window.update(cx, |c, _, _| c.state_json()["dictation"].clone())?) };
    let drawn = |name: &str, cx: &mut AsyncApp| -> Result<bool> { Ok(window.update(cx, |c, _, _| c.control_bounds(&agent_name, name))?.is_some()) };
    let dir = std::env::temp_dir().join(format!("wheel-gpui-dictation-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("no-models"))?;
    let _cleanup = SpeechCleanup(dir.clone());
    window.update(cx, |c, _, cx| {
        c.set_draft(&agent_name, String::new());
        cx.notify();
    })?;
    draw(window, None, cx)?;
    ensure!(drawn("dictate", cx)?, "the composer drew no microphone");

    // No model: the press asks, naming what the download fetches.
    // SAFETY: as in SpeechCleanup.
    unsafe { std::env::set_var("WHEEL_SPEECH_MODELS", dir.join("no-models")) };
    press_named(&native, window, &agent_name, "dictate", cx).await?;
    let mut asked = Value::Null;
    for _ in 0..50 {
        draw(window, None, cx)?;
        asked = state(cx)?;
        if asked["phase"] == "asking" && drawn("dictation download", cx)? {
            break;
        }
        tick(cx, 50).await;
    }
    ensure!(asked["phase"] == "asking" && asked["owner"] == agent_name.as_str() && drawn("dictation cancel", cx)?, "with no model the microphone asked nothing: {asked}");
    let prompt = window.update(cx, |c, _, _| c.dictation_prompt_text())?;
    for named in ["Parakeet TDT 0.6b v3", "670.6 MB", "huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8", "Silero VAD", "no-models"] {
        ensure!(prompt.contains(named), "the prompt does not name {named:?}: {prompt:?}");
    }
    draw(window, Some(output.join("dictation-prompt.png")), cx)?;
    press_named(&native, window, &agent_name, "dictation cancel", cx).await?;
    for _ in 0..50 {
        if state(cx)?["phase"] == "idle" {
            break;
        }
        tick(cx, 50).await;
    }
    draw(window, None, cx)?;
    ensure!(state(cx)?["phase"] == "idle" && !drawn("dictation download", cx)?, "Cancel left the prompt: {}", state(cx)?);

    // Hold ⌘E to talk: the chord going down starts dictation as the microphone does (with no
    // model, the prompt asks), and letting it go stops it, in a composer and in a terminal.
    let dictated = |prefix: &str, cx: &mut AsyncApp| -> Result<usize> { Ok(window.update(cx, |c, _, _| c.presses.iter().filter(|p| p.starts_with(prefix)).count())?) };
    let before = (dictated("dictate hold ", cx)?, dictated("dictate release ", cx)?);
    talk_chord(window, true, cx)?;
    let mut held = Value::Null;
    for _ in 0..50 {
        draw(window, None, cx)?;
        held = state(cx)?;
        if held["phase"] == "asking" {
            break;
        }
        tick(cx, 50).await;
    }
    ensure!(held["phase"] == "asking" && held["owner"] == agent_name.as_str(), "holding ⌘E started no dictation: {held}");
    // ⌘ let go first: macOS sends no key up for E then, so the modifier change alone ends it.
    let any: gpui::AnyWindowHandle = window.into();
    any.update(cx, |_, w, cx| {
        w.dispatch_event(gpui::PlatformInput::ModifiersChanged(gpui::ModifiersChangedEvent { modifiers: gpui::Modifiers::default(), capslock: Default::default() }), cx);
    })?;
    tick(cx, 100).await;
    let holds = (dictated("dictate hold ", cx)? - before.0, dictated("dictate release ", cx)? - before.1);
    ensure!(holds == (1, 1), "one hold of ⌘E should start once and stop once, got {holds:?}");
    draw(window, None, cx)?;
    press_named(&native, window, &agent_name, "dictation cancel", cx).await?;
    for _ in 0..50 {
        if state(cx)?["phase"] == "idle" {
            break;
        }
        tick(cx, 50).await;
    }
    ensure!(state(cx)?["phase"] == "idle", "the ⌘E hold left dictation in {}", state(cx)?);

    // The same over a terminal pane, whose prompt is drawn over its last lines.
    let (agent_pane, terminal) = window.update(cx, |c, _, _| {
        let shown = c.scene().0;
        let pane = |kind: &str| shown.iter().find(|p| p.leaf.kind == kind).map(|p| p.leaf.id.clone());
        (pane("agent"), pane("terminal"))
    })?;
    let (agent_pane, terminal) = (agent_pane.context("no agent pane shown")?, terminal.context("no terminal pane shown")?);
    let owner = format!("term:{terminal}");
    let focus = |pane: &str, cx: &mut AsyncApp| -> Result<()> {
        window.update(cx, |c, _, cx| {
            c.focus_pane(pane);
            cx.notify();
        })?;
        draw(window, None, cx)
    };
    focus(&terminal, cx)?;
    talk_chord(window, true, cx)?;
    let mut over_terminal = Value::Null;
    for _ in 0..50 {
        draw(window, None, cx)?;
        over_terminal = state(cx)?;
        if over_terminal["phase"] == "asking" {
            break;
        }
        tick(cx, 50).await;
    }
    ensure!(over_terminal["owner"] == owner.as_str(), "holding ⌘E on a terminal started {over_terminal}");
    talk_chord(window, false, cx)?;
    tick(cx, 100).await;
    draw(window, None, cx)?;
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&owner, "dictation cancel"))?.is_some(), "the terminal drew no model prompt");
    draw(window, Some(output.join("terminal-dictation-prompt.png")), cx)?;
    press_named(&native, window, &owner, "dictation cancel", cx).await?;
    for _ in 0..50 {
        if state(cx)?["phase"] == "idle" {
            break;
        }
        tick(cx, 50).await;
    }
    ensure!(state(cx)?["phase"] == "idle", "Cancel over the terminal left {}", state(cx)?);
    focus(&agent_pane, cx)?;
    let hold = json!({"composer": held["phase"], "terminal": over_terminal["phase"]});
    let Some(models) = dictation_models() else {
        let report = json!({"asked": asked["phase"], "prompt": prompt, "hold": hold, "transcribed": "not run: WHEEL_CHECK_SPEECH_MODELS names no folder holding the models"});
        return Ok((Run { connection, layouts, window, native, markers, output }, report));
    };

    // The model on the Mac: record, stop, and the words land in the draft.
    let clip = dir.join("clip.wav");
    spoken_clip(&clip, "Run cargo test in the daemon.")?;
    // SAFETY: as in SpeechCleanup.
    unsafe {
        std::env::set_var("WHEEL_SPEECH_MODELS", &models);
        std::env::set_var("WHEEL_DICTATION_FILE", &clip);
    }
    window.update(cx, |c, _, cx| {
        c.set_draft(&agent_name, "Then".into());
        cx.notify();
    })?;
    draw(window, None, cx)?;
    press_named(&native, window, &agent_name, "dictate", cx).await?;
    let mut recording = Value::Null;
    for _ in 0..50 {
        recording = state(cx)?;
        if recording["phase"] == "recording" {
            break;
        }
        tick(cx, 50).await;
    }
    ensure!(recording["phase"] == "recording" && recording["model_on_disk"] == true, "the press started no recording: {recording}");
    draw(window, None, cx)?;
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&agent_name, "dictation discard"))?.is_some(), "while recording the composer drew no Cancel");
    // The stand-in file is fed at speaking pace: the level moves and the words show before the stop.
    for _ in 0..600 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        recording = state(cx)?;
        if recording["open"] != "" || recording["settled"] != "" {
            break;
        }
    }
    ensure!(recording["levels"].as_u64() > Some(0) && (recording["open"] != "" || recording["settled"] != ""), "nothing was heard while recording: {recording}");
    draw(window, None, cx)?;
    draw(window, Some(output.join("composer-dictating.png")), cx)?;
    ensure!(window.update(cx, |c, _, _| c.draft(&agent_name))? == "Then", "the draft changed while recording");
    // Cancel leaves the draft as it was; a second recording is stopped.
    press_named(&native, window, &agent_name, "dictation discard", cx).await?;
    tick(cx, 100).await;
    let (cancelled, kept) = (state(cx)?, window.update(cx, |c, _, _| c.draft(&agent_name))?);
    ensure!(cancelled["phase"] == "idle" && kept == "Then", "Cancel left {kept:?}; state {cancelled}");
    draw(window, None, cx)?;
    press_named(&native, window, &agent_name, "dictate", cx).await?;
    tick(cx, 400).await;
    press_named(&native, window, &agent_name, "dictate", cx).await?;
    let started = std::time::Instant::now();
    let mut heard = Value::Null;
    // The first press loads Parakeet: several seconds.
    while started.elapsed() < Duration::from_secs(120) {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        heard = state(cx)?;
        if heard["phase"] == "idle" {
            break;
        }
    }
    let draft = window.update(cx, |c, _, _| c.draft(&agent_name))?;
    ensure!(heard["heard"]["owner"] == agent_name.as_str() && draft.starts_with("Then ") && draft.to_lowercase().contains("cargo test"), "dictation left the draft {draft:?}; state {heard}");
    draw(window, None, cx)?;
    draw(window, Some(output.join("dictation-done.png")), cx)?;
    window.update(cx, |c, _, cx| {
        c.set_draft(&agent_name, String::new());
        cx.notify();
    })?;
    // Held over a terminal, the words are typed at its cursor and nothing presses Return.
    focus(&terminal, cx)?;
    talk_chord(window, true, cx)?;
    for _ in 0..50 {
        if state(cx)?["phase"] == "recording" {
            break;
        }
        tick(cx, 50).await;
    }
    draw(window, Some(output.join("terminal-dictating.png")), cx)?;
    tick(cx, 400).await;
    talk_chord(window, false, cx)?;
    // The fixture's shell echoes nothing and prints `PTY:<line>` for each line it is given, so the
    // words show only once Return is pressed here.
    let started_terminal = std::time::Instant::now();
    while started_terminal.elapsed() < Duration::from_secs(60) && !(state(cx)?["phase"] == "idle" && state(cx)?["heard"]["owner"] == owner.as_str()) {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
    }
    let screen = |cx: &mut AsyncApp| -> Result<String> {
        draw(window, None, cx)?;
        Ok(window.update(cx, |c, _, _| c.terminal_text(&terminal))?.unwrap_or_default())
    };
    pump(&mut connection, 1000, &mut layouts, window, cx).await?;
    let unsent = screen(cx)?;
    ensure!(!unsent.to_lowercase().contains("cargo test"), "dictation pressed Return in the terminal: {unsent:?}");
    window.update(cx, |c, _, cx| c.key(&gpui::KeyDownEvent { keystroke: wheel_gpui::keymap::KeyChord::parse("enter").unwrap().keystroke(), is_held: false, prefer_character_input: false }, cx))?;
    let entered = std::time::Instant::now();
    let mut sent = String::new();
    while entered.elapsed() < Duration::from_secs(10) && !sent.to_lowercase().contains("cargo test") {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        sent = screen(cx)?;
    }
    ensure!(sent.to_lowercase().contains("cargo test"), "the dictated words never reached the terminal: {sent:?}; state {}", state(cx)?);
    draw(window, Some(output.join("terminal-dictated.png")), cx)?;
    focus(&agent_pane, cx)?;
    let report = json!({"asked": asked["phase"], "prompt": prompt, "hold": hold, "draft": draft, "transcribed_ms": started.elapsed().as_millis() as u64});
    Ok((Run { connection, layouts, window, native, markers, output }, report))
}

/// The round button at the composer's end (wheel-eg4e.19.31) and voice mode behind it
/// (wheel-e1xk.11): voice with nothing typed, Send with a draft, Stop while the agent works; with no
/// models voice names the download; its pill takes the composer's place, every other agent pane
/// loses its composer, and the pill floats over the window while its pane is off screen, its name
/// leading back; with the models it hears a spoken turn (a `say` clip standing in for the
/// microphone), sends it, speaks the reply (silently), mutes, and X closes it and gives the lease
/// back.
async fn voice_mode(run: Run, agent_pane: String, agent_name: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let state = |cx: &mut AsyncApp| -> Result<Value> { Ok(window.update(cx, |c, _, _| c.state_json()["voice"].clone())?) };
    let drawn = |name: &str, cx: &mut AsyncApp| -> Result<bool> { Ok(window.update(cx, |c, _, _| c.control_bounds(&agent_name, name))?.is_some()) };
    let bounds = |name: &str, cx: &mut AsyncApp| -> Result<Option<(f32, f32, f32, f32)>> { Ok(window.update(cx, |c, _, _| c.control_bounds(&agent_name, name))?.map(|b| (b.0, b.1, b.2, b.3))) };
    let busy = |cx: &mut AsyncApp| -> Result<bool> { Ok(window.update(cx, |c, _, _| c.transcripts.get(&agent_name).is_some_and(|t| t.busy()))?) };
    let dir = std::env::temp_dir().join(format!("wheel-gpui-voice-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("no-models"))?;
    let _cleanup = SpeechCleanup(dir.clone());

    // Empty and idle: the round button is voice mode; with a draft it is Send; while the agent
    // works, Stop; each in the same place and size.
    window.update(cx, |c, _, cx| {
        c.set_draft(&agent_name, String::new());
        cx.notify();
    })?;
    draw(window, None, cx)?;
    ensure!(drawn("voice", cx)? && !drawn("send", cx)? && !drawn("stop", cx)? && drawn("dictate", cx)?, "an empty composer drew no voice button beside the microphone");
    let voice_at = bounds("voice", cx)?;
    draw(window, Some(output.join("composer-empty.png")), cx)?;
    window.update(cx, |c, _, cx| {
        c.set_draft(&agent_name, "hello there".into());
        cx.notify();
    })?;
    draw(window, None, cx)?;
    if !(drawn("send", cx)? && !drawn("voice", cx)?) {
        let (draft, controls) = window.update(cx, |c, _, _| (c.draft(&agent_name), c.controls_drawn(&agent_name)))?;
        anyhow::bail!("a draft drew no Send: draft {draft:?}, controls {controls:?}");
    }
    let send_at = bounds("send", cx)?;
    draw(window, Some(output.join("composer-text.png")), cx)?;
    window.update(cx, |c, _, cx| {
        c.set_draft(&agent_name, String::new());
        cx.notify();
    })?;
    draw(window, None, cx)?;
    // A slow turn, sent through the CLI so the composer stays empty: the round button is Stop.
    let mut slow = std::process::Command::new(std::env::var("WHEEL_CLIENT_CLI")?)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "send", "--timeout", "60", &agent_pane, "work slowly 3"])
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?;
    let mut stop_at = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if busy(cx)? && drawn("stop", cx)? {
            stop_at = bounds("stop", cx)?;
            draw(window, Some(output.join("composer-working.png")), cx)?;
            break;
        }
    }
    ensure!(stop_at.is_some(), "the round button drew no Stop while the agent worked");
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if slow.try_wait()?.is_some() && !busy(cx)? {
            break;
        }
    }
    let _ = slow.kill();
    let _ = slow.wait();
    ensure!(voice_at == send_at && send_at == stop_at, "the round button moved between states: voice {voice_at:?}, send {send_at:?}, stop {stop_at:?}");
    ensure!(!busy(cx)?, "the slow turn never ended");
    draw(window, None, cx)?;

    // Zoomed, as the full view of a short grid pane is.
    let mut run = Run { connection, layouts, window, native, markers, output };
    zoom_pane(&mut run, &agent_pane, true, cx).await?;
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    draw(window, None, cx)?;

    // No models: voice names what it would download and waits.
    // SAFETY: as in SpeechCleanup.
    unsafe { std::env::set_var("WHEEL_SPEECH_MODELS", dir.join("no-models")) };
    press_named(&native, window, &agent_name, "voice", cx).await?;
    let mut asking = Value::Null;
    for _ in 0..50 {
        pump(&mut connection, 50, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        asking = state(cx)?;
        if asking["phase"] == "asking" && drawn("voice-download", cx)? {
            break;
        }
    }
    ensure!(asking["phase"] == "asking" && drawn("voice-download", cx)? && drawn("voice-pill", cx)?, "with no models voice asked nothing: {asking}");
    ensure!(!drawn("composer", cx)? && !drawn("draft", cx)?, "the voiced pane still draws its composer beside the pill");
    draw(window, Some(output.join("voice-asking.png")), cx)?;

    // Voice mode has the microphone, so a dictation asked for meanwhile is refused.
    wheel_gpui::speech::send(wheel_gpui::speech::Cmd::DictationToggle { agent: agent_name.clone(), window: "check".into() });
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let dictation = window.update(cx, |c, _, _| c.state_json()["dictation"].clone())?;
    ensure!(dictation["phase"] == "idle", "dictation started while voice mode was open: {dictation}");

    // Another agent pane beside it draws no composer while voice talks to this one.
    let mut run = Run { connection, layouts, window, native, markers, output };
    zoom_pane(&mut run, &agent_pane, false, cx).await?;
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let (ok, out, err) = run_pumped(&["pane", "split", &agent_pane, "right"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane split for the second agent failed: {err}");
    let other_pane = out.lines().last().unwrap_or_default().trim().to_owned();
    let (ok, out, err) = run_pumped(&["pane", "start", &other_pane, "agent"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane start for the second agent failed: {err}");
    let other: Value = serde_json::from_str(&out).unwrap_or_default();
    let other_agent = other["agent"].as_str().unwrap_or_default().to_owned();
    let other_drawn = |name: &str, cx: &mut AsyncApp| -> Result<bool> { Ok(window.update(cx, |c, _, _| c.control_bounds(&other_agent, name))?.is_some()) };
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if window.update(cx, |c, _, _| c.transcripts.contains_key(&other_agent))? && drawn("voice-pill", cx)? {
            break;
        }
    }
    draw(window, None, cx)?;
    ensure!(window.update(cx, |c, _, _| c.transcripts.contains_key(&other_agent))?, "the second agent {other_agent} in {other_pane} never came up: {out}");
    ensure!(!other_drawn("composer", cx)? && !other_drawn("draft", cx)? && !other_drawn("voice", cx)?, "the second agent pane draws a composer while voice talks to {agent_name}");
    // Its hidden composer takes no key: a stored draft stays unsent through Enter.
    window.update(cx, |c, _, _| {
        c.set_draft(&other_agent, "unseen draft".into());
        c.focus_pane(&other_pane);
    })?;
    let rows_before = window.update(cx, |c, _, _| c.transcripts.get(&other_agent).map_or(0, |t| t.rows.len()))?;
    press(window, &[chord("enter")], cx)?;
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let (rows_after, draft) = window.update(cx, |c, _, _| (c.transcripts.get(&other_agent).map_or(0, |t| t.rows.len()), c.draft(&other_agent)))?;
    ensure!(rows_after == rows_before && draft == "unseen draft", "Enter in the hidden composer of {other_pane} sent its draft: rows {rows_before} -> {rows_after}, draft {draft:?}");
    window.update(cx, |c, _, cx| {
        c.set_draft(&other_agent, String::new());
        cx.notify();
    })?;
    ensure!(drawn("voice-pill", cx)? && !drawn("voice-float", cx)? && state(cx)?["session"]["place"] == "docked", "with its pane on screen the pill is not docked: {}", state(cx)?);
    // In the short pane the pill and its X stay inside the pane: the prompt gives way, not them.
    let pane_frame: Vec<f32> = serde_json::from_value(window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()]["frame"].clone())?).unwrap_or_default();
    let end = bounds("voice-end", cx)?;
    ensure!(pane_frame.len() == 4 && end.is_some_and(|e| e.1 + e.3 <= pane_frame[1] + pane_frame[3] && e.0 + e.2 <= pane_frame[0] + pane_frame[2]) && drawn("voice-download", cx)?, "the pill's X {end:?} is past the small pane {pane_frame:?}, or Download went with the prompt");
    draw(window, Some(output.join("voice-docked-beside.png")), cx)?;

    // The other pane zoomed hides the voiced one: the pill floats over the window, voice goes on.
    let mut run = Run { connection, layouts, window, native, markers, output };
    zoom_pane(&mut run, &other_pane, true, cx).await?;
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    draw(window, None, cx)?;
    let floating = state(cx)?;
    ensure!(floating["session"]["place"] == "floating" && floating["phase"] != "off" && drawn("voice-float", cx)? && drawn("voice-name", cx)?, "with its pane off screen the pill did not float: {floating}");
    ensure!(!other_drawn("composer", cx)?, "the zoomed second agent pane draws a composer under the floating pill");
    draw(window, Some(output.join("voice-floating.png")), cx)?;
    // Its name leads back to the voiced pane.
    press_named(&native, window, &agent_name, "voice-name", cx).await?;
    for _ in 0..30 {
        pump(&mut connection, 50, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if state(cx)?["session"]["place"] == "docked" {
            break;
        }
    }
    ensure!(state(cx)?["session"]["place"] == "docked" && !drawn("voice-float", cx)? && drawn("voice-pill", cx)?, "the floating pill's name did not lead back: {}", state(cx)?);
    // Move Voice to This Pane, with the keyboard in the second agent pane: the pill and the
    // composers swap places, then it moves back.
    for (to_pane, to_agent, from_agent) in [(&other_pane, &other_agent, &agent_name), (&agent_pane, &agent_name, &other_agent)] {
        window.update(cx, |c, _, _| c.focus_pane(to_pane))?;
        draw(window, None, cx)?;
        ensure!(window.update(cx, |c, _, _| c.action_enabled("voice-here"))?, "Move Voice to This Pane is not offered in {to_pane}");
        window.update(cx, |c, _, cx| c.run_action("voice-here", cx))?;
        for _ in 0..30 {
            pump(&mut connection, 50, &mut layouts, window, cx).await?;
            draw(window, None, cx)?;
            if state(cx)?["session"]["agent"] == to_agent.as_str() {
                break;
            }
        }
        let moved = state(cx)?;
        let has = |agent: &str, name: &str, cx: &mut AsyncApp| -> Result<bool> { Ok(window.update(cx, |c, _, _| c.control_bounds(agent, name))?.is_some()) };
        ensure!(moved["session"]["agent"] == to_agent.as_str() && has(to_agent, "voice-pill", cx)? && !has(to_agent, "composer", cx)? && !has(from_agent, "composer", cx)? && !has(from_agent, "voice-pill", cx)?,
            "Move Voice to This Pane did not move the pill to {to_agent}: {moved}");
        if to_agent == &other_agent {
            draw(window, Some(output.join("voice-moved.png")), cx)?;
        }
    }
    let (ok, _, err) = run_pumped(&["pane", "close", &other_pane], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane close for the second agent failed: {err}");
    // Focusing the panes above revived and lapsed the second pane's zoom; the zoom button is
    // pressed once the grid has stopped moving, where its frame is.
    for _ in 0..60 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if window.update(cx, |c, _, _| c.state_json()["grid_motion"]["moving"] != true)? {
            break;
        }
    }
    let mut run = Run { connection, layouts, window, native, markers, output };
    zoom_pane(&mut run, &agent_pane, true, cx).await?;
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    draw(window, None, cx)?;
    press_named(&native, window, &agent_name, "voice-end", cx).await?;
    for _ in 0..30 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if state(cx)?["phase"] == "off" && state(cx)?["session"].is_null() {
            break;
        }
    }
    ensure!(state(cx)?["phase"] == "off" && !drawn("voice-pill", cx)? && drawn("composer", cx)?, "X left the asking pill open: {}", state(cx)?);
    let Some(models) = check_models() else {
        let report = json!({"asked": asking["phase"], "floated": floating["session"]["place"], "turn": "not run: WHEEL_CHECK_SPEECH_MODELS names no folder holding the models"});
        let mut run = Run { connection, layouts, window, native, markers, output };
        zoom_pane(&mut run, &agent_pane, false, cx).await?;
        return Ok((run, report));
    };

    let clip = dir.join("turn.wav");
    spoken_clip(&clip, "Please run the tests in the daemon, and then tell me which of them failed and why, so I can look at each one.")?;
    // SAFETY: as in SpeechCleanup.
    unsafe {
        std::env::set_var("WHEEL_SPEECH_MODELS", &models);
        std::env::set_var("WHEEL_VOICE_FILE", &clip);
        std::env::set_var("WHEEL_VOICE_SILENT", "1");
    }
    press_named(&native, window, &agent_name, "voice", cx).await?;
    // A half-typed message stays in the box while speech goes on its own.
    window.update(cx, |c, _, _| c.set_draft(&agent_name, "half typed".into()))?;
    let started = std::time::Instant::now();
    let mut seen: Vec<String> = vec![];
    let mut heard = String::new();
    let mut words: Vec<String> = vec![];
    let mut v = Value::Null;
    while started.elapsed() < Duration::from_secs(120) {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        v = state(cx)?;
        let phase = v["phase"].as_str().unwrap_or("").to_owned();
        let word = v["word"].as_str().unwrap_or("").to_owned();
        if words.last() != Some(&word) {
            words.push(word);
        }
        // The words show in the bar while they are being said; the last picture has the most.
        if phase == "hearing" && v["heard"].as_str().is_some_and(|h| !h.is_empty()) {
            draw(window, None, cx)?;
            draw(window, Some(output.join("voice-hearing.png")), cx)?;
            heard = v["heard"].as_str().unwrap_or("").to_owned();
        }
        if seen.last() != Some(&phase) {
            if phase == "listening" && !seen.contains(&phase) {
                draw(window, None, cx)?;
                draw(window, Some(output.join("voice-listening.png")), cx)?;
            }
            if phase == "speaking" {
                draw(window, None, cx)?;
                draw(window, Some(output.join("voice-speaking.png")), cx)?;
            }
            seen.push(phase.clone());
        }
        if seen.iter().any(|p| p == "speaking") && phase == "listening" {
            break;
        }
    }
    let seconds = started.elapsed().as_secs_f32();
    ensure!(v["word"] == "Listening", "the bar never said the voice agent is up: words {words:?}; {v}");
    ensure!(!heard.is_empty(), "no words showed while the clip was heard: phases {seen:?}; {v}");
    ensure!(v["session"]["holder"].is_string(), "voice mode holds no lease: {v}");
    let spoken = v["last_user"].as_str().unwrap_or("").to_lowercase();
    ensure!(spoken.contains("run the tests"), "voice sent {spoken:?}, not the clip's words; phases {seen:?}; {v}");
    let draft = window.update(cx, |c, _, _| c.draft(&agent_name))?;
    ensure!(draft == "half typed" && !spoken.contains("half typed"), "speech took the draft: draft {draft:?}, sent {spoken:?}");
    window.update(cx, |c, _, _| c.set_draft(&agent_name, String::new()))?;
    ensure!(seen.iter().any(|p| p == "speaking") && v["caption"].as_str().is_some_and(|c| c.contains("echo")), "the reply was not spoken: phases {seen:?}; {v}");
    draw(window, None, cx)?;
    ensure!(drawn("voice-pill", cx)? && drawn("voice-orb", cx)? && drawn("voice-mute", cx)? && drawn("voice-end", cx)?, "the pill lacks its controls");

    press_named(&native, window, &agent_name, "voice-mute", cx).await?;
    for _ in 0..20 {
        pump(&mut connection, 50, &mut layouts, window, cx).await?;
        if state(cx)?["muted"] == true {
            break;
        }
    }
    draw(window, None, cx)?;
    ensure!(state(cx)?["muted"] == true, "mute did not mute: {}", state(cx)?);
    draw(window, Some(output.join("voice-muted.png")), cx)?;
    press_named(&native, window, &agent_name, "voice-mute", cx).await?;
    let holder = v["session"]["holder"].clone();
    // Words that were not taken stay on the bar, and its button sends them.
    window.update(cx, |c, _, cx| {
        c.keep_unsent(&agent_name, "send me again");
        cx.notify();
    })?;
    draw(window, None, cx)?;
    ensure!(drawn("voice-retry", cx)?, "kept words offered no way to send them");
    draw(window, Some(output.join("voice-unsent.png")), cx)?;
    press_named(&native, window, &agent_name, "voice-retry", cx).await?;
    let mut sent_again = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if state(cx)?["last_user"] == "send me again" && !drawn("voice-retry", cx)? {
            sent_again = true;
            break;
        }
    }
    ensure!(sent_again, "Send again did not send the kept words: {}", state(cx)?);
    // Refused words for a conversation voice is not on go to its draft.
    window.update(cx, |c, _, _| c.say("no-such-agent", "refused words".into()))?;
    let mut refused = String::new();
    for _ in 0..30 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        refused = window.update(cx, |c, _, _| c.draft("no-such-agent"))?;
        if !refused.is_empty() {
            break;
        }
    }
    ensure!(refused == "refused words", "a refused spoken message left {refused:?}");
    press_named(&native, window, &agent_name, "voice-end", cx).await?;
    for _ in 0..30 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if state(cx)?["phase"] == "off" {
            break;
        }
    }
    draw(window, None, cx)?;
    let closed = state(cx)?;
    ensure!(closed["phase"] == "off" && closed["session"].is_null() && !drawn("voice-pill", cx)? && drawn("voice", cx)?, "X left voice mode open: {closed}");
    let report = json!({"asked": asking["phase"], "floated": floating["session"]["place"], "phases": seen, "words": words, "sent": spoken, "caption": v["caption"], "lease_holder": holder, "seconds": seconds});
    let mut run = Run { connection, layouts, window, native, markers, output };
    zoom_pane(&mut run, &agent_pane, false, cx).await?;
    Ok((run, report))
}

/// Attachments: a dropped file and a pasted image become chips and go out as paths.
async fn attachments(run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    let pane_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()].clone());
    let key = |native: &Native, text: &str, code: u16| {
        native.call(json!({"op":"post_key","text":text,"code":code}));
    };
    let draft_now = |cx: &mut AsyncApp| -> Result<String> { Ok(pane_now(cx)?["draft"].as_str().unwrap_or_default().to_owned()) };
    // Attachments (wheel-ynjo.10.4.2): a file dropped on the composer and an image pasted with
    // Command-V become chips; × on the image's chip deletes the copy it wrote; the message goes
    // out with each path in backticks on its own line after the text, and the chips empty. A
    // drop with nothing typed sends the path alone on Return.
    let attach_dir = std::env::temp_dir().join(format!("wheel-gpui-attach-{}", std::process::id()));
    std::fs::create_dir_all(&attach_dir)?;
    /// Removes the folders the step wrote, whether it passes or fails.
    struct Cleanup(Vec<PathBuf>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for dir in &self.0 {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
    let mut cleanup = Cleanup(vec![attach_dir.clone()]);
    let attach_file = attach_dir.join("notes for agent.txt");
    std::fs::write(&attach_file, "attached from the GPUI check\n".repeat(60))?;
    let log_tail = |cx: &mut AsyncApp| -> Result<Vec<String>> { Ok(window.update(cx, |c, _, _| c.toast_log.iter().rev().take(8).cloned().collect())?) };
    let attachments_now = |cx: &mut AsyncApp| -> Result<Vec<Value>> { Ok(pane_now(cx)?["composer"]["attachments"].as_array().cloned().unwrap_or_default()) };
    let clip_at = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "plus"))?.ok_or_else(|| anyhow::anyhow!("the composer drew no +"))?;
    let drop_at = gpui::point(gpui::px(clip_at.0 + 120.), gpui::px(clip_at.1 + clip_at.3 / 2.));
    // Through the untyped handle: a typed update holds the Client, which the drop then updates.
    let drop_window: gpui::AnyWindowHandle = window.into();
    let drop_files = |files: Vec<PathBuf>, cx: &mut AsyncApp| drop_window.update(cx, |_, w, cx| {
        w.dispatch_event(gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Entered { position: drop_at, paths: gpui::ExternalPaths(files.into()) }), cx);
        w.dispatch_event(gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Pending { position: drop_at }), cx);
        // What `FileDropEvent::Submit` sends, without the app activation it asks for: the hidden
        // check host never takes the person's focus.
        w.dispatch_event(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Left, position: drop_at, modifiers: Default::default(), click_count: 1 }), cx);
    });
    drop_files(vec![attach_file.clone()], cx)?;
    tick(cx, 150).await;
    draw(window, None, cx)?;
    let dropped = attachments_now(cx)?;
    ensure!(dropped.len() == 1 && dropped[0]["name"] == "notes for agent.txt" && dropped[0]["detail"] == "2 KB", "a file dropped on the composer at {drop_at:?} (+ at {clip_at:?}) gave chips {dropped:?}; log {:?}", log_tail(cx)?);
    let mut png = vec![];
    image::RgbaImage::from_fn(48, 32, |x, y| image::Rgba([(x * 5) as u8, 120, (y * 7) as u8, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    let paste_image = |png: &[u8], cx: &mut AsyncApp| cx.update(|app| app.write_to_clipboard(gpui::ClipboardItem { entries: vec![gpui::ClipboardEntry::Image(gpui::Image::from_bytes(gpui::ImageFormat::Png, png.to_vec()))] }));
    paste_image(&png, cx);
    native.call(json!({"op":"post_key","text":"v","code":9,"command":true}));
    tick(cx, 300).await;
    draw(window, None, cx)?;
    let pasted = attachments_now(cx)?;
    let first_image = PathBuf::from(pasted.get(1).and_then(|c| c["path"].as_str()).unwrap_or_default());
    let attachments_folder = std::env::temp_dir().join("wheel-attachments");
    cleanup.0.extend(first_image.parent().map(std::path::Path::to_owned));
    ensure!(pasted.len() == 2 && pasted[1]["image"] == true && pasted[1]["name"].as_str().is_some_and(|n| n.starts_with("Image-") && n.ends_with(".png")) && first_image.starts_with(&attachments_folder) && first_image.exists(),
        "Command-V with an image on the clipboard gave chips {pasted:?}");
    let chips_drawn = ["attachment:notes for agent.txt", "plus"].iter().all(|id| window.update(cx, |c, _, _| c.control_bounds(&agent_name, id)).ok().flatten().is_some());
    ensure!(chips_drawn, "the chips row was not drawn: {:?}", window.update(cx, |c, _, _| c.control_bounds(&agent_name, "chips"))?);
    tick(cx, 300).await;
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-composer-attachments.png")), cx)?;
    let image_name = pasted[1]["name"].as_str().unwrap_or_default().to_owned();
    let remove_at = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("attachment:remove:{image_name}")))?.ok_or_else(|| anyhow::anyhow!("no × on the pasted image's chip"))?;
    press(&native, remove_at);
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let removed_copy = !first_image.parent().is_some_and(std::path::Path::exists) && attachments_now(cx)?.len() == 1;
    ensure!(removed_copy, "× on {image_name}: folder still there {}, chips {:?}", first_image.parent().is_some_and(std::path::Path::exists), attachments_now(cx)?);
    paste_image(&png, cx);
    // Edit › Paste, validated as AppKit validates it while GPUI's view holds the keyboard: GPUI's
    // app delegate answers `paste:`, and an item whose tag names no GPUI action locked it for good.
    // The hidden window is never active, so the delegate leaves the item disabled; the menu's
    // action, dispatched as the delegate dispatches it, pastes.
    let menu_paste = native.call(json!({"op":"menu_key","key":"v"}));
    ensure!(menu_paste["item"] == "Paste", "Edit › Paste while the composer holds the keyboard: {menu_paste}");
    window.update(cx, |_, w, cx| w.dispatch_action(Box::new(wheel_gpui::main_menu::Paste), cx))?;
    tick(cx, 300).await;
    let image_path = attachments_now(cx)?.get(1).and_then(|c| c["path"].as_str()).unwrap_or_default().to_owned();
    ensure!(!image_path.is_empty(), "the Edit menu's Paste attached nothing: {:?}", attachments_now(cx)?);
    cleanup.0.extend(std::path::Path::new(&image_path).parent().map(std::path::Path::to_owned));
    let rows_before_attach = rows(cx)?.1.len();
    type_line(&native, "see attached", cx).await;
    let expected_message = format!("see attached\n\n`{}`\n`{image_path}`", attach_file.display());
    let mut attach_sent = false;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let (state, all) = rows(cx)?;
        attach_sent = all.iter().skip(rows_before_attach).any(|r| matches!(&r.kind, Kind::User { text, .. } if *text == expected_message));
        if attach_sent && state == "ready" {
            break;
        }
    }
    ensure!(attach_sent && attachments_now(cx)?.is_empty() && draft_now(cx)?.is_empty(), "the message with attachments: sent {attach_sent}, chips {:?}, draft {:?}, rows {:?}", attachments_now(cx)?, draft_now(cx)?, &rows(cx)?.1[rows_before_attach..]);
    let read_attach = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "read", &agent_pane])
        .output()?;
    let read_attach = String::from_utf8_lossy(&read_attach.stdout).to_string();
    let attachment_path_in_message = read_attach.contains(&format!("`{}`", attach_file.display())) && read_attach.contains(&format!("`{image_path}`"));
    ensure!(attachment_path_in_message, "wheel agent read lacks the backticked paths {} and {image_path}: {}", attach_file.display(), read_attach.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect::<String>());
    drop_files(vec![attach_dir.clone()], cx)?;
    tick(cx, 150).await;
    let folder_chip = attachments_now(cx)?;
    ensure!(folder_chip.len() == 1 && folder_chip[0]["detail"] == "Folder", "a dropped folder gave chips {folder_chip:?}");
    key(&native, "\r", 36);
    let alone = format!("`{}`", attach_dir.display());
    let mut alone_sent = false;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let (state, all) = rows(cx)?;
        alone_sent = all.iter().any(|r| matches!(&r.kind, Kind::User { text, .. } if *text == alone));
        if alone_sent && state == "ready" {
            break;
        }
    }
    ensure!(alone_sent && attachments_now(cx)?.is_empty(), "Return with only a folder attached: sent {alone_sent}, chips {:?}", attachments_now(cx)?);
    drop(cleanup);
    let attachments_report = json!({"menu_paste": menu_paste, "dropped": dropped[0]["name"], "dropped_detail": dropped[0]["detail"], "pasted_image": image_name, "removed_copy": removed_copy,
        "message": expected_message, "attachment_path_in_message": attachment_path_in_message, "folder_alone_sent": alone_sent});
    Ok((Run { connection, layouts, window, native, markers, output }, attachments_report))
}

/// The Conversations popover, the Recent shortcut, and a Codex pane streaming a reply.
async fn conversations(run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, &'static str, usize, String, String, bool, Value, usize, bool, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    // The Conversations popover (wheel-ynjo.10.5.1): the pane menu's Conversations… lists the
    // fake agent's conversations for its directory, New conversation empties the transcript and
    // wheeld names a new id, and the earlier conversation's row brings its rows back.
    let convs_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.conversations_json());
    let log_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.toast_log.clone());
    let rows_before_new = rows(cx)?.1.len();
    ensure!(rows_before_new > 0, "the agent has no rows before the conversations check");
    // The popover opens through `open_conversations`, which the empty pane's Recent list also calls.
    ensure!(window.update(cx, |c, _, _| c.open_conversations(&agent_pane))?, "open_conversations refused the agent pane");
    let conversations_from = "api";
    let mut listing = Value::Null;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        listing = convs_now(cx)?;
        if listing["listing"] != "loading" {
            break;
        }
    }
    ensure!(listing["listing"] == "loaded", "the conversations popover never listed: {listing}");
    let listed = listing["rows"].as_array().map(Vec::len).unwrap_or(0);
    let old_id = listing["rows"].as_array().and_then(|r| r.iter().find(|r| r["current"] == true)).and_then(|r| r["id"].as_str()).map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("no conversation listed as current: {listing}"))?;
    draw(window, Some(output.join("client-conversations.png")), cx)?;
    // A search for words no conversation holds lists none; Backspace brings them back.
    type_text(&native, "zq", cx).await;
    let searched = convs_now(cx)?;
    ensure!(searched["query"] == "zq" && searched["rows"].as_array().is_some_and(Vec::is_empty), "searching `zq`: {searched}");
    erase(&native, 2, cx).await;
    ensure!(convs_now(cx)?["rows"].as_array().map(Vec::len) == Some(listed), "Backspace did not bring the {listed} rows back: {}", convs_now(cx)?);
    draw(window, None, cx)?;
    let new_at = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "conversation:new"))?.ok_or_else(|| anyhow::anyhow!("no New conversation row drawn"))?;
    press(&native, new_at);
    let mut emptied = false;
    for _ in 0..150 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if convs_now(cx)?.is_null() && rows(cx)?.1.is_empty() {
            emptied = true;
            break;
        }
    }
    let new_id = log_now(cx)?.iter().rev().find_map(|l| l.strip_prefix(&format!("agent {agent_name} is in conversation ")).map(str::to_owned));
    ensure!(emptied && new_id.is_some(), "New conversation: popover {}, {} rows, log {:?}", convs_now(cx)?, rows(cx)?.1.len(), log_now(cx)?.iter().rev().take(6).collect::<Vec<_>>());
    let new_id = new_id.unwrap_or_default();
    let new_id_differs = new_id != old_id;
    ensure!(new_id_differs, "New conversation kept id {old_id}");
    // The empty transcript's Recent shortcut (wheel-ynjo.10.5.4): the conversation just left is
    // among at most three cards, and Show all… opens the Conversations popover.
    let recent_report = {
        let recent_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.recent_json(&agent_name));
        let mut recent = Value::Null;
        for _ in 0..100 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            draw(window, None, cx)?;
            recent = recent_now(cx)?;
            if recent["listing"] == "loaded" {
                break;
            }
        }
        let cards = recent["cards"].as_array().cloned().unwrap_or_default();
        ensure!(recent["listing"] == "loaded" && (1..=3).contains(&cards.len()), "the empty transcript's Recent shortcut: {recent}");
        ensure!(cards.iter().any(|c| c["id"] == old_id.as_str()) && cards.iter().all(|c| c["id"] != new_id.as_str()), "Recent should list {old_id} and not the current {new_id}: {recent}");
        draw(window, Some(output.join("client-recent-conversations.png")), cx)?;
        let card_drawn = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("recent:{old_id}")))?.is_some();
        ensure!(card_drawn, "the Recent card for {old_id} was listed but not drawn: {recent}");
        let show_all = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "recent:show-all"))?.ok_or_else(|| anyhow::anyhow!("no Show all… drawn: {recent}"))?;
        press(&native, show_all);
        let mut opened = Value::Null;
        for _ in 0..100 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            opened = convs_now(cx)?;
            if opened["listing"] == "loaded" {
                break;
            }
        }
        let show_all_opens = opened["pane"] == agent_pane.as_str() && opened["listing"] == "loaded";
        ensure!(show_all_opens, "Show all… did not open the Conversations popover over {agent_pane}: {opened}");
        window.update(cx, |c, _, _| c.close_conversations())?;
        json!({"cards": cards.len(), "card_drawn": card_drawn, "show_all_opens": show_all_opens, "titles": cards.iter().map(|c| c["title"].clone()).collect::<Vec<_>>(),
            "ages": cards.iter().map(|c| c["age"].clone()).collect::<Vec<_>>()})
    };
    type_line(&native, "in the new one", cx).await;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.0 == "ready" && rows(cx)?.1.len() >= 2 {
            break;
        }
    }
    ensure!(window.update(cx, |c, _, _| c.open_conversations(&agent_pane))?, "Conversations are gone after the switch");
    let mut old_row = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        old_row = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("conversation:{old_id}")))?;
        if old_row.is_some() {
            break;
        }
    }
    let old_row = old_row.ok_or_else(|| anyhow::anyhow!("the second listing has no row for {old_id}: {}", convs_now(cx).unwrap_or_default()))?;
    let relisted = convs_now(cx)?;
    ensure!(relisted["rows"].as_array().is_some_and(|r| r.iter().any(|r| r["id"] == new_id.as_str() && r["current"] == true)), "the new conversation {new_id} is not the current row: {relisted}");
    press(&native, old_row);
    let mut resumed_rows = 0;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let (_, held) = rows(cx)?;
        if convs_now(cx)?.is_null() && held.iter().any(|r| matches!(&r.kind, Kind::User { text, .. } if text == "show tools")) {
            resumed_rows = held.len();
            break;
        }
    }
    ensure!(resumed_rows > 0, "resuming {old_id}: popover {}, rows {:?}", convs_now(cx)?, rows(cx)?.1.iter().take(4).map(|r| format!("{:?}", r.kind)).collect::<Vec<_>>());
    // A Codex pane (wheel-fake-agent app-server) streams a reply to a message typed into it.
    let wheel = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?;
        ensure!(out.status.success(), "wheel {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let (Run { mut connection, mut layouts, window, native, markers, output }, elsewhere_report) = conversation_open_elsewhere(Run { connection, layouts, window, native, markers, output }, agent_pane.clone(), cli_path.clone(), old_id.clone(), cx).await?;
    let codex_pane = wheel(&["pane", "split", &agent_pane, "right"])?.lines().last().unwrap_or_default().to_owned();
    let codex_started: Value = serde_json::from_str(&wheel(&["pane", "start", &codex_pane, "agent", "--agent", "codex"])?)?;
    let codex_agent = codex_started["agent"].as_str().unwrap_or_default().to_owned();
    let codex_rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&codex_agent).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    for _ in 0..150 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if codex_rows(cx)?.0 == "ready" {
            break;
        }
    }
    ensure!(codex_rows(cx)?.0 == "ready", "the Codex pane {codex_pane} ({codex_agent}) never came up ready: {:?}", codex_rows(cx)?.0);
    // A click on a pane's body gives it the keyboard, as it does the agent pane above.
    let click_pane = |native: &Native, pane: &str, cx: &mut AsyncApp| -> Result<()> {
        draw(window, None, cx)?;
        let f = window.update(cx, |c, _, _| c.state_json()["panes"][pane]["frame"].clone())?;
        let f: Vec<f64> = serde_json::from_value(f.clone()).map_err(|_| anyhow::anyhow!("pane {pane} has no frame: {f}"))?;
        let at = [f[0] + f[2] / 2., f[1] + f[3] / 2.];
        native.call(json!({"op":"post_mouse","kind":"down","point":at}));
        native.call(json!({"op":"post_mouse","kind":"up","point":at}));
        Ok(())
    };
    click_pane(&native, &codex_pane, cx)?;
    tick(cx, 300).await;
    let codex_focus = window.update(cx, |c, _, _| (c.focus.current.clone(), c.state_json()))?;
    ensure!(codex_focus.0.as_deref() == Some(codex_pane.as_str()), "clicking the Codex pane did not focus it: focus {:?}, its frame {}, grid motion {}, last link {}, focus key {}",
        codex_focus.0, codex_focus.1["panes"][codex_pane.as_str()]["frame"], codex_focus.1["grid_motion"], codex_focus.1["last_link"], codex_focus.1["focus_key"]);
    type_line(&native, "hello codex", cx).await;
    let mut codex_pane_streams = false;
    for _ in 0..150 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if codex_rows(cx)?.1.iter().any(|r| matches!(&r.kind, Kind::Reply(t) if !t.is_empty())) {
            codex_pane_streams = true;
            break;
        }
    }
    draw(window, Some(output.join("client-codex-pane.png")), cx)?;
    ensure!(codex_pane_streams, "the Codex pane streamed no reply: state {:?}, rows {:?}", codex_rows(cx)?.0, codex_rows(cx)?.1.iter().map(|r| format!("{:?}", r.kind)).collect::<Vec<_>>());
    wheel(&["pane", "close", &codex_pane])?;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.state_json()["panes"][codex_pane.as_str()].is_null())? {
            break;
        }
    }
    Ok((Run { connection, layouts, window, native, markers, output }, conversations_from, listed, old_id, new_id, new_id_differs, recent_report, resumed_rows, codex_pane_streams, elsewhere_report))
}

/// A conversation another pane is in: a second Claude pane's popover marks `old_id`, which
/// `agent_pane` is in, as open there, and pressing its row shows and focuses that pane instead of
/// resuming the conversation in the second one.
async fn conversation_open_elsewhere(run: Run, agent_pane: String, cli_path: String, old_id: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let convs_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.conversations_json());
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    let wheel = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?;
        ensure!(out.status.success(), "wheel {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let second = wheel(&["pane", "split", &agent_pane, "right"])?.lines().last().unwrap_or_default().to_owned();
    let started: Value = serde_json::from_str(&wheel(&["pane", "start", &second, "agent"])?)?;
    let second_agent = started["agent"].as_str().unwrap_or_default().to_owned();
    let mut listed = Value::Null;
    for _ in 0..150 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.transcripts.contains_key(&second_agent))? && convs_now(cx)?.is_null() {
            window.update(cx, |c, _, _| c.open_conversations(&second))?;
        }
        listed = convs_now(cx)?;
        if listed["listing"] == "loaded" && listed["pane"] == second.as_str() {
            break;
        }
    }
    let row = listed["rows"].as_array().and_then(|r| r.iter().find(|r| r["id"] == old_id.as_str()).cloned()).unwrap_or_default();
    ensure!(row["open_in"] == agent_pane.as_str(), "the second pane's row for {old_id} is not marked open in {agent_pane}: {listed}");
    let mut bounds = None;
    for _ in 0..20 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        bounds = window.update(cx, |c, _, _| c.control_bounds(&second_agent, &format!("conversation:{old_id}")))?;
        if bounds.is_some() {
            break;
        }
    }
    draw(window, Some(output.join("client-conversation-open-elsewhere.png")), cx)?;
    let bounds = bounds.ok_or_else(|| anyhow::anyhow!("the open-elsewhere row for {old_id} was not drawn"))?;
    press(&native, bounds);
    let mut focused = None;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        focused = window.update(cx, |c, _, _| c.focus.current.clone())?;
        if focused.as_deref() == Some(agent_pane.as_str()) && convs_now(cx)?.is_null() {
            break;
        }
    }
    ensure!(focused.as_deref() == Some(agent_pane.as_str()) && convs_now(cx)?.is_null(), "pressing the open-elsewhere row left focus on {focused:?}, popover {}", convs_now(cx)?);
    wheel(&["pane", "close", &second])?;
    let report = json!({"marked": row["open_in"], "focused": focused});
    Ok((Run { connection, layouts, window, native, markers, output }, report))
}

/// The Conversations popover drops a page of a listing a newer one replaced, and a search pages
/// through every conversation on its own: a match past the first page shows with no scroll.
async fn conversation_paging(run: Run, agent_pane: String, agent_name: String, cli_path: String, old_id: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let convs_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.conversations_json());
    let listing_reqs = |c: &Client| -> Vec<u64> {
        let mut reqs: Vec<u64> = c.conversations.reqs.iter().filter(|(_, r)| matches!(r, wheel_gpui::conversations::Req::List { more: false, .. })).map(|(k, _)| *k).collect();
        reqs.sort_unstable();
        reqs
    };
    let until_loaded = async |connection: &mut Connection, layouts: &mut usize, what: &str, cx: &mut AsyncApp| -> Result<Value> {
        for _ in 0..100 {
            pump(connection, 100, layouts, window, cx).await?;
            let now = window.update(cx, |c, _, _| c.conversations_json())?;
            if now["listing"] == "loaded" && now["loading_more"] == false {
                return Ok(now);
            }
        }
        anyhow::bail!("{what}: the popover never finished listing: {}", window.update(cx, |c, _, _| c.conversations_json())?)
    };
    // A first listing's page arriving after a second listing began changes nothing: the popover
    // opens, opens again before either answer, and the first one's page, carrying a row wheeld
    // never listed, arrives while the second waits.
    let (first, second) = window.update(cx, |c, _, _| {
        c.open_conversations(&agent_pane);
        let first = listing_reqs(c);
        c.open_conversations(&agent_pane);
        (first, listing_reqs(c))
    })?;
    ensure!(first.len() == 1 && second.len() == 2 && second[0] == first[0], "two openings should wait on two listings: {first:?} then {second:?}");
    let stale = wheel_proto::ConversationInfo { id: "stale-row".into(), cwd: String::new(), title: Some("A page of the replaced listing".into()), updated_at: None, current: false, last_reply: None };
    let page = ServerMsg::Conversations { req: first[0], agent: agent_name.clone(), conversations: vec![stale], more: false };
    cx.update(|app| wheel_gpui::deliver(app, window, Event::Message(Box::new(page))))?;
    let after_stale = convs_now(cx)?;
    ensure!(after_stale["listing"] == "loading", "the replaced listing's page filled the popover: {after_stale}");
    let fresh = until_loaded(&mut connection, &mut layouts, "the second listing", cx).await?;
    let fresh_ids: Vec<String> = fresh["rows"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_str().map(str::to_owned)).collect();
    ensure!(!fresh_ids.iter().any(|i| i == "stale-row") && fresh_ids.contains(&old_id), "the second listing should hold {old_id} and no stale row: {fresh}");
    window.update(cx, |c, _, _| c.close_conversations())?;
    // A search finds a conversation on the second page: 25 more conversations sit in the stand-in
    // Claude's store, older than the agent's own, and the oldest names a word no other holds.
    let wheel = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?;
        ensure!(out.status.success(), "wheel {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let claude_home = PathBuf::from(wheel(&["config", "get", "agent.claude.home"])?);
    ensure!(claude_home.is_absolute(), "agent.claude.home is unset: {claude_home:?}");
    let store = std::fs::read_dir(claude_home.join("projects")).into_iter().flatten().flatten().map(|e| e.path())
        .find(|dir| dir.join(format!("{old_id}.jsonl")).exists())
        .ok_or_else(|| anyhow::anyhow!("no store under {claude_home:?} holds {old_id}.jsonl"))?;
    // The seeded files leave the store on every way out of this step, a failed one included.
    struct RemovedOnDrop(Vec<PathBuf>);
    impl Drop for RemovedOnDrop {
        fn drop(&mut self) {
            for path in &self.0 {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    const SEEDED: u64 = 25;
    let base = now_ms() & 0xffff_ffff_0000;
    let mut seeded = RemovedOnDrop(vec![]);
    let mut needle_id = String::new();
    for i in 0..SEEDED {
        let id = format!("00000000-0000-4000-9000-{:012x}", base + i);
        let prompt = if i == SEEDED - 1 { "Where does the zebrafinch parser live?".to_owned() } else { format!("Paging filler {i}") };
        let lines = [
            json!({"type": "user", "sessionId": id, "message": {"role": "user", "content": prompt}}),
            json!({"type": "assistant", "sessionId": id, "message": {"role": "assistant", "content": [{"type": "text", "text": format!("Filler reply {i}.")}]}}),
        ];
        let path = store.join(format!("{id}.jsonl"));
        std::fs::write(&path, lines.iter().map(|l| format!("{l}\n")).collect::<String>())?;
        seeded.0.push(path.clone());
        // Two days old and a minute older each, so the agent's own conversations list first.
        let at = std::time::SystemTime::now() - Duration::from_secs(2 * 86_400 + 60 * i);
        std::fs::File::options().write(true).open(&path)?.set_modified(at)?;
        if i == SEEDED - 1 {
            needle_id = id;
        }
    }
    window.update(cx, |c, _, _| c.open_conversations(&agent_pane))?;
    let first_page = until_loaded(&mut connection, &mut layouts, "the first page", cx).await?;
    let first_rows = first_page["rows"].as_array().map(Vec::len).unwrap_or(0);
    ensure!(first_rows == wheel_gpui::conversations::PAGE as usize && first_page["more"] == true, "the first page should hold {} rows with more after: {first_page}", wheel_gpui::conversations::PAGE);
    ensure!(first_page["rows"].as_array().is_some_and(|r| r.iter().all(|r| r["id"] != needle_id.as_str())), "{needle_id} is on the first page, so the search proves no paging: {first_page}");
    // The ask for page 2 names the first page's last row; the log is a capped ring, so the check
    // looks for that one line rather than counting.
    let (_, before, before_id) = window.update(cx, |c, _, _| c.conversations.next_page())?.ok_or_else(|| anyhow::anyhow!("the first page leaves no next page to ask for: {first_page}"))?;
    let page_two_ask = format!("conversations ask {agent_name} for {} after {before} {before_id}", wheel_gpui::conversations::PAGE);
    type_text(&native, "zebrafinch", cx).await;
    let mut found = Value::Null;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        found = convs_now(cx)?;
        if found["rows"].as_array().is_some_and(|r| r.iter().any(|r| r["id"] == needle_id.as_str())) {
            break;
        }
    }
    let asked_page_two = window.update(cx, |c, _, _| c.toast_log.iter().any(|l| *l == page_two_ask))?;
    let rows: Vec<String> = found["rows"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_str().map(str::to_owned)).collect();
    ensure!(found["query"] == "zebrafinch" && rows == [needle_id.clone()], "searching `zebrafinch` should list {needle_id} alone after paging (asked for page 2: {asked_page_two}): {found}");
    ensure!(asked_page_two, "the search found {needle_id} without asking for page 2 (`{page_two_ask}`): {found}");
    draw(window, Some(output.join("client-conversations-search-page-2.png")), cx)?;
    window.update(cx, |c, _, _| c.close_conversations())?;
    drop(seeded);
    Ok((Run { connection, layouts, window, native, markers, output }, json!({
        "stale_dropped": true, "second_listing_rows": fresh_ids.len(), "first_page_rows": first_rows, "seeded": SEEDED, "asked_page_two": asked_page_two, "found": needle_id,
    })))
}

/// Fork from a reply, and the reply's copy and play buttons.
async fn fork_and_reply_buttons(run: Run, agent_pane: String, agent_name: String, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, usize, String, usize, Value, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    let wheel = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?;
        ensure!(out.status.success(), "wheel {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let click_pane = |native: &Native, pane: &str, cx: &mut AsyncApp| -> Result<()> {
        draw(window, None, cx)?;
        let f = window.update(cx, |c, _, _| c.state_json()["panes"][pane]["frame"].clone())?;
        let f: Vec<f64> = serde_json::from_value(f.clone()).map_err(|_| anyhow::anyhow!("pane {pane} has no frame: {f}"))?;
        let at = [f[0] + f[2] / 2., f[1] + f[3] / 2.];
        native.call(json!({"op":"post_mouse","kind":"down","point":at}));
        native.call(json!({"op":"post_mouse","kind":"up","point":at}));
        Ok(())
    };
    let log_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.toast_log.clone());
    // Fork from a reply (wheel-ynjo.10.5.2): the last reply of the resumed conversation's first
    // turn draws the branch button on a line under it; a press forks the conversation through that
    // turn into a new agent pane right of this one, and `wheel agent read` gives the fork's rows,
    // which hold that one prompt and end at that reply.
    let fork_lines: Vec<usize> = serde_json::from_value(window.update(cx, |c, _, _| c.state_json()["reply_ends"][agent_name.as_str()].clone())?).unwrap_or_default();
    let (fork_row, fork_text) = window.update(cx, |c, _, _| {
        let t = &c.transcripts[&agent_name];
        let can = c.can_fork(&agent_name);
        let ix = fork_lines.iter().copied().find(|&i| t.fork_turns(i, can).is_some());
        let text = ix.and_then(|i| match &t.rows[i].kind { Kind::Reply(x) => Some(x.clone()), _ => None });
        (ix, text.unwrap_or_default())
    })?;
    let fork_row = fork_row.ok_or_else(|| anyhow::anyhow!("no reply of {agent_name} draws a fork line: {fork_lines:?}"))?;
    let first_turn = window.update(cx, |c, _, _| c.transcripts[&agent_name].fork_turns(fork_row, c.can_fork(&agent_name)))?;
    ensure!(first_turn == Some(1), "the first fork line, row {fork_row}, forks through {first_turn:?} turns");
    window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, fork_row);
        cx.notify();
    })?;
    let mut fork_at = None;
    for _ in 0..20 {
        draw(window, None, cx)?;
        fork_at = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("fork:{fork_row}")))?;
        if fork_at.is_some() {
            break;
        }
        tick(cx, 100).await;
    }
    let fork_at = fork_at.ok_or_else(|| anyhow::anyhow!("row {fork_row} of {agent_name} drew no fork button"))?;
    // The reply's copy button (wheel-ynjo.10.5.5): on the same line, left of the fork button, as
    // RowView.swift's `actions`; it puts the reply's Markdown on the clipboard.
    let reply_buttons = {
        let at = |id: &str, cx: &mut AsyncApp| -> Result<Option<(f32, f32, f32, f32)>> { Ok(window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("{id}:{fork_row}")))?) };
        let mut buttons = vec![];
        let mut lefts = vec![];
        for id in ["copy", "play", "fork"] {
            if let Some(b) = at(id, cx)? {
                buttons.push(id);
                lefts.push(b.0);
            }
        }
        ensure!(buttons == ["copy", "fork"] && lefts.windows(2).all(|w| w[0] < w[1]), "the turn end {fork_row} drew buttons {buttons:?} at x {lefts:?}");
        // The buttons draw only while the pointer rests on the reply: it goes there first.
        let copy = at("copy", cx)?.ok_or_else(|| anyhow::anyhow!("row {fork_row} drew no copy button"))?;
        native.call(json!({"op":"post_mouse","kind":"move","point":[f64::from(copy.0 + copy.2 / 2.), f64::from(copy.1 + copy.3 / 2.)]}));
        tick(cx, 100).await;
        draw(window, None, cx)?;
        draw(window, Some(output.join("client-reply-buttons.png")), cx)?;
        press(&native, at("copy", cx)?.ok_or_else(|| anyhow::anyhow!("row {fork_row}'s copy button went"))?);
        tick(cx, 150).await;
        let copied = cx.update(|app| app.read_from_clipboard().and_then(|i| i.text())).unwrap_or_default();
        ensure!(copied == fork_text, "the copy button put {copied:?} on the clipboard, not {fork_text:?}");
        json!({"row": fork_row, "buttons": buttons, "x": lefts, "copied": copied == fork_text})
    };
    press(&native, fork_at);
    let mut forked = None;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        forked = log_now(cx)?.iter().rev().find_map(|l| l.strip_prefix("forked into ").map(str::to_owned));
        if forked.is_some() {
            break;
        }
    }
    let refused = window.update(cx, |c, _, _| c.state_json()["composer_errors"][agent_name.as_str()].clone())?;
    let forked = forked.ok_or_else(|| anyhow::anyhow!("the fork never started: refused {refused}, log {:?}", log_now(cx).unwrap_or_default().iter().rev().take(6).collect::<Vec<_>>()))?;
    let (fork_agent, fork_pane) = forked.split_once(" in pane ").map(|(a, p)| (a.to_owned(), p.to_owned())).unwrap_or_default();
    let mut fork_rows = vec![];
    for _ in 0..50 {
        let read: Value = serde_json::from_str(&wheel(&["agent", "read", &fork_agent, "--json"])?)?;
        let events: Vec<wheel_proto::StampedEvent> = serde_json::from_value(read["events"].clone())?;
        let mut t = wheel_gpui::transcript::Transcript::default();
        for e in &events {
            t.event(&e.event);
        }
        fork_rows = t.rows;
        if !fork_rows.is_empty() {
            break;
        }
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
    }
    let prompts = fork_rows.iter().filter(|r| matches!(r.kind, Kind::User { .. })).count();
    let ends_at_reply = matches!(fork_rows.iter().rev().find(|r| matches!(r.kind, Kind::Reply(_))).map(|r| &r.kind), Some(Kind::Reply(x)) if *x == fork_text);
    ensure!(prompts == 1 && ends_at_reply, "the fork {fork_agent} holds {prompts} prompts and ends {:?}, not at {fork_text:?}", fork_rows.last().map(|r| &r.kind));
    let mut fork_pane_right = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        let panes = window.update(cx, |c, _, _| c.state_json()["panes"].clone())?;
        let (a, f) = (&panes[agent_pane.as_str()]["frame"], &panes[fork_pane.as_str()]["frame"]);
        if let (Some(a), Some(f)) = (a.as_array(), f.as_array()) {
            fork_pane_right = f[0].as_f64() > a[0].as_f64();
            break;
        }
    }
    draw(window, Some(output.join("client-fork.png")), cx)?;
    ensure!(fork_pane_right, "the fork's pane {fork_pane} is not right of {agent_pane}");
    wheel(&["pane", "close", &fork_pane])?;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.state_json()["panes"][fork_pane.as_str()].is_null())? {
            break;
        }
    }
    let fork_report = json!({"row": fork_row, "lines": fork_lines, "agent": fork_agent, "pane": fork_pane, "prompts": prompts, "ends_at_reply": ends_at_reply, "right_of_source": fork_pane_right});
    let fork_rows = fork_rows.len();
    click_pane(&native, &agent_pane, cx)?;
    tick(cx, 300).await;
    Ok((Run { connection, layouts, window, native, markers, output }, fork_row, fork_text, fork_rows, reply_buttons, fork_report))
}

/// The message menu, a 1000-message conversation scrolling within a frame, and the way
/// back to the terminal.
async fn message_menu_and_scroll(run: Run, agent_pane: String, agent_name: String, cli_path: String, old_id: String, splits_above: Vec<wheel_gpui::layout::SplitStep>, click: [f64; 2], fork_row: usize, fork_text: String, cx: &mut AsyncApp) -> Result<(Run, Value, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let rows = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.transcripts.get(&agent_name).map(|t| (t.state.clone(), t.rows.clone())).unwrap_or_default());
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    let set_ratio = |split: &str, ratio: f64| -> Result<()> {
        let out = std::process::Command::new(&cli_path)
            .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "pane", "ratio", split, &ratio.to_string()]).output()?;
        ensure!(out.status.success(), "pane ratio {split} {ratio}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok(())
    };
    let pane_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()].clone());
    let draft_now = |cx: &mut AsyncApp| -> Result<String> { Ok(pane_now(cx)?["draft"].as_str().unwrap_or_default().to_owned()) };
    let key = |native: &Native, text: &str, code: u16| {
        native.call(json!({"op":"post_key","text":text,"code":code}));
    };
    let wheel = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?;
        ensure!(out.status.success(), "wheel {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    // The message menu (wheel-ynjo.10.5.3): a control-click on the reply the fork came from opens
    // its three items; Copy message as Markdown puts the reply's source on the clipboard, Copy
    // message the text as drawn, and Attach message as context quotes it at the top of the draft
    // and gives the composer the keyboard. A right press on the person's message opens it too, and
    // a press on a tool row opens none.
    let menu_window: gpui::AnyWindowHandle = window.into();
    let message_at = |row: usize, cx: &mut AsyncApp| -> Result<Option<(f32, f32, f32, f32)>> { Ok(window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("message:{row}")))?) };
    let menu_now = |cx: &mut AsyncApp| -> Result<Value> { Ok(window.update(cx, |c, _, _| c.state_json()["message_menu"].clone())?) };
    let open_on = |row: usize, cx: &mut AsyncApp| -> Result<(f32, f32, f32, f32)> {
        window.update(cx, |c, _, cx| {
        c.reveal(&agent_name, row);
        cx.notify();
    })?;
        for _ in 0..20 {
            draw(window, None, cx)?;
            if let Some(b) = message_at(row, cx)? {
                return Ok(b);
            }
        }
        Err(anyhow::anyhow!("row {row} of {agent_name} recorded no message bounds"))
    };
    let mut message_menu_report = json!({});
    let mut menu_items = Value::Null;
    for (action, then) in [("markdown", "copied_markdown"), ("copy", "copied_plain"), ("attach", "attached")] {
        let b = open_on(fork_row, cx)?;
        let p = [f64::from(b.0 + 12.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p,"control":true}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p,"control":true}));
        tick(cx, 150).await;
        draw(window, None, cx)?;
        let menu = menu_now(cx)?;
        ensure!(menu["open"]["row"] == json!(fork_row) && menu["open"]["agent"] == json!(agent_name), "a control-click on reply {fork_row} at {p:?} left the message menu {menu} (presses {:?})", window.update(cx, |c, _, _| c.presses.clone())?);
        if menu_items.is_null() {
            menu_items = menu["items"].clone();
            draw(window, Some(output.join("client-message-menu.png")), cx)?;
        }
        let item = window.update(cx, |c, _, _| c.control_bounds(&agent_name, &format!("message-menu:{action}")))?.ok_or_else(|| anyhow::anyhow!("the message menu drew no {action} item"))?;
        let menu_before = menu_now(cx)?;
        press(&native, item);
        tick(cx, 150).await;
        draw(window, None, cx)?;
        ensure!(menu_now(cx)?["open"].is_null(), "the message menu stayed open after {action}");
        let pressed = format!("item {item:?}, menu {menu_before}, presses {:?}", window.update(cx, |c, _, _| c.presses.iter().rev().take(6).cloned().collect::<Vec<_>>())?);
        let clipboard = cx.update(|app| app.read_from_clipboard().and_then(|i| i.text())).unwrap_or_default();
        match action {
            "markdown" => {
                ensure!(clipboard == fork_text, "Copy message as Markdown put {clipboard:?} on the clipboard, not {fork_text:?}; {pressed}");
                message_menu_report[then] = json!(true);
            }
            "copy" => {
                ensure!(!clipboard.is_empty() && fork_text.contains(clipboard.lines().next().unwrap_or_default().trim()), "Copy message put {clipboard:?} on the clipboard for {fork_text:?}");
                message_menu_report[then] = json!(clipboard);
            }
            _ => {
                let draft = draft_now(cx)?;
                let quote_first = fork_text.lines().next().unwrap_or_default();
                let focused = window.update(cx, |c, _, _| c.state_json()["focus_key"].clone())?;
                ensure!(draft.starts_with(&format!("> {quote_first}")) && draft.ends_with("\n\n"), "after Attach message as context the draft is {draft:?}");
                ensure!(focused == json!(agent_pane), "after Attach message as context the focus is {focused}, not {agent_pane}");
                message_menu_report["attached_draft_starts_with_quote"] = json!(true);
                message_menu_report["draft"] = json!(draft);
                message_menu_report["focus_after_attach"] = focused;
                draw(window, Some(output.join("client-message-attached.png")), cx)?;
                erase(&native, draft.chars().count(), cx).await;
                ensure!(draft_now(cx)?.is_empty(), "the attached quote did not erase: {:?}", draft_now(cx)?);
            }
        }
    }
    message_menu_report["copied_markdown"] = json!(message_menu_report["copied_markdown"] == true);
    message_menu_report["items"] = json!(menu_items.as_array().map(|a| a.iter().filter(|t| *t != "-").cloned().collect::<Vec<_>>()).unwrap_or_default());
    message_menu_report["lines"] = menu_items;
    // A right press on the person's message, then a press away closes it.
    let user_row = window.update(cx, |c, _, _| c.transcripts[&agent_name].rows.iter().take(fork_row).rposition(|r| matches!(r.kind, Kind::User { .. })))?
        .ok_or_else(|| anyhow::anyhow!("no message of the person's before reply {fork_row}"))?;
    let b = open_on(user_row, cx)?;
    let at = gpui::point(gpui::px(b.0 + 12.), gpui::px(b.1 + b.3 / 2.));
    menu_window.update(cx, |_, w, cx| {
        w.dispatch_event(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: gpui::MouseButton::Right, position: at, modifiers: Default::default(), click_count: 1, first_mouse: false }), cx);
        w.dispatch_event(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Right, position: at, modifiers: Default::default(), click_count: 1 }), cx);
    })?;
    tick(cx, 100).await;
    draw(window, None, cx)?;
    let on_user = menu_now(cx)?;
    ensure!(on_user["open"]["row"] == json!(user_row), "a right press on the person's message {user_row} left the menu {on_user}");
    message_menu_report["right_press_on_user_row"] = json!(user_row);
    key(&native, "\u{1b}", 53);
    tick(cx, 100).await;
    draw(window, None, cx)?;
    ensure!(menu_now(cx)?["open"].is_null(), "Escape left the message menu open: {}", menu_now(cx)?);
    let tool_row = window.update(cx, |c, _, _| c.transcripts[&agent_name].rows.iter().position(|r| matches!(r.kind, Kind::Tool { .. })))?;
    if let Some(row) = tool_row {
        let opened = window.update(cx, |c, _, _| c.open_message_menu(&agent_name, row, 300., 300.))?;
        ensure!(!opened && menu_now(cx)?["open"].is_null(), "tool row {row} opened a message menu");
        message_menu_report["tool_row_opens_none"] = json!(row);
    }
    // A 1000-message conversation scrolls without dropping frames (wheel-ynjo.10.6): the check
    // writes a Claude Code transcript of 500 turns beside the one the agent is in, resumes it,
    // scrolls the column from its end to its top and back with wheel events, and times each frame
    // (the event and the whole draw). The column follows the stream at its end and stops while
    // scrolled up.
    // The fixture gives the stand-in Claude its own home (`agent.claude.home`); its store is there.
    let claude_home = PathBuf::from(wheel(&["config", "get", "agent.claude.home"])?);
    ensure!(claude_home.is_absolute(), "agent.claude.home is unset: {claude_home:?}");
    let store = std::fs::read_dir(claude_home.join("projects"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|dir| dir.join(format!("{old_id}.jsonl")).exists())
        .ok_or_else(|| anyhow::anyhow!("no store under {claude_home:?} holds {old_id}.jsonl"))?;
    let seed_id = format!("00000000-0000-4000-8000-{:012x}", now_ms() & 0xffff_ffff_ffff);
    let seed_path = store.join(format!("{seed_id}.jsonl"));
    let mut seed = String::new();
    for i in 0..500 {
        let reply = match i % 4 {
            0 => format!("Turn {i} reads the **parser** and the `lexer` together.\n\nThe second paragraph says what pass {i} changed, long enough to wrap across the column at its usual width, so the row takes two or three lines of the pane."),
            1 => format!("Three things in turn {i}:\n\n- the first item\n- the second, with `code`\n- the third"),
            2 => format!("Turn {i} runs:\n\n```rust\nfn main() {{\n    println!(\"{i}\");\n}}\n```"),
            _ => format!("## Turn {i}\n\n| file | lines |\n| --- | --- |\n| a.rs | {i} |\n| b.rs | 4 |"),
        };
        for entry in [
            json!({"type": "user", "sessionId": seed_id, "message": {"role": "user", "content": format!("Question {i}: what does pass {i} change?")}}),
            json!({"type": "assistant", "sessionId": seed_id, "message": {"role": "assistant", "content": [{"type": "text", "text": reply}]}}),
            json!({"type": "system", "subtype": "turn_duration", "sessionId": seed_id}),
        ] {
            seed.push_str(&entry.to_string());
            seed.push('\n');
        }
    }
    // The seeded transcript sits in the Claude Code store the fake agent reads, so it goes on every
    // way out of this section, a failed step included.
    struct RemovedOnDrop(PathBuf);
    impl Drop for RemovedOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    std::fs::write(&seed_path, seed)?;
    let seed_file = RemovedOnDrop(seed_path);
    window.update(cx, |c, _, _| c.switch_conversation(&agent_name, Some(&seed_id)))?;
    let mut seeded = 0;
    for _ in 0..300 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        let (state, held) = rows(cx)?;
        if state == "ready" && held.len() >= 1000 {
            seeded = held.len();
            break;
        }
    }
    ensure!(seeded >= 1000, "resuming the seeded {seed_id}: {} rows, state {:?}", rows(cx)?.1.len(), rows(cx)?.0);
    draw(window, None, cx)?;
    let pane_frame: Vec<f64> = serde_json::from_value(window.update(cx, |c, _, _| c.state_json()["panes"][agent_pane.as_str()]["frame"].clone())?)?;
    let wheel_at = gpui::point(gpui::px((pane_frame[0] + pane_frame[2] / 2.) as f32), gpui::px((pane_frame[1] + pane_frame[3] * 0.3) as f32));
    let column_now = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.column_scroll(&agent_name));
    // One wheel step and the frame it causes, timed together in milliseconds: the main thread's
    // CPU time, which a busy machine's preemption leaves alone, and the wall time beside it.
    let step = |dy: f32, cx: &mut AsyncApp| -> Result<(f64, f64)> {
        let any: gpui::AnyWindowHandle = window.into();
        let (started, cpu_started) = (std::time::Instant::now(), thread_cpu_ms());
        any.update(cx, |_, w, cx| {
            w.dispatch_event(gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent { position: wheel_at, delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(dy))), modifiers: Default::default(), touch_phase: gpui::TouchPhase::Moved }), cx);
            w.draw(cx).clear();
        })?;
        Ok((thread_cpu_ms() - cpu_started, started.elapsed().as_secs_f64() * 1000.))
    };
    let at_end = column_now(cx)?;
    ensure!(at_end.is_some_and(|(top, _, following)| top == seeded && following), "the resumed column is not at its end and following: {at_end:?} of {seeded} rows");
    let frames_before = window.update(cx, |c, _, _| c.frames)?;
    let (mut times, mut walls) = (vec![], vec![]);
    let mut tops = std::collections::HashSet::new();
    let mut reached_top = false;
    for _ in 0..4000 {
        let (cpu, wall) = step(120., cx)?;
        times.push(cpu);
        walls.push(wall);
        let now = column_now(cx)?.unwrap_or_default();
        tops.insert(now.0);
        if now.0 == 0 && now.1 == 0. {
            reached_top = true;
            break;
        }
    }
    ensure!(reached_top, "4000 wheel steps up never reached the top: {:?}", column_now(cx)?);
    let first_drawn = window.update(cx, |c, _, _| c.drawn_texts(&agent_name).iter().any(|d| d.row == 0 && d.text.starts_with("Question 0")))?;
    ensure!(first_drawn, "at the top the first row is not drawn: {:?}", window.update(cx, |c, _, _| c.drawn_texts(&agent_name).iter().take(3).map(|d| (d.row, d.text.clone())).collect::<Vec<_>>())?);
    let drawn_at_top = window.update(cx, |c, _, _| c.drawn_texts(&agent_name).iter().map(|d| d.row).collect::<std::collections::BTreeSet<_>>().len())?;
    draw(window, Some(output.join("client-transcript-top.png")), cx)?;
    // Scrolled up, a reply to a message sent from elsewhere (the CLI) leaves the column where it
    // is; a message the person sends from the composer takes it back to the end instead.
    let sent_up = std::process::Command::new(&cli_path)
        .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "agent", "send", &agent_pane, "while scrolled up", "--timeout", "30"])
        .output()?;
    ensure!(sent_up.status.success(), "agent send while scrolled up failed: {}{}", String::from_utf8_lossy(&sent_up.stdout), String::from_utf8_lossy(&sent_up.stderr));
    let mut answered_up = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        let (state, held) = rows(cx)?;
        if state == "ready" && held.iter().any(|r| matches!(&r.kind, Kind::Reply(t) if t.contains("while scrolled up"))) {
            answered_up = true;
            break;
        }
    }
    let stayed = column_now(cx)?;
    ensure!(answered_up && stayed.is_some_and(|(top, offset, following)| top == 0 && offset == 0. && !following), "a reply while scrolled to the top moved the column: answered {answered_up}, column {stayed:?}");
    let total = rows(cx)?.1.len();
    let mut reached_end = false;
    for _ in 0..4000 {
        let (cpu, wall) = step(-120., cx)?;
        times.push(cpu);
        walls.push(wall);
        if column_now(cx)?.is_some_and(|(top, _, following)| top == total && following) {
            reached_end = true;
            break;
        }
    }
    ensure!(reached_end, "4000 wheel steps down never reached the end and followed again: {:?} of {total}", column_now(cx)?);
    let frames = window.update(cx, |c, _, _| c.frames)? - frames_before;
    // Back at the end, the next reply is followed.
    type_line(&native, "back at the end", cx).await;
    let mut followed = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        let (state, held) = rows(cx)?;
        if state == "ready" && held.iter().any(|r| matches!(&r.kind, Kind::Reply(t) if t.contains("back at the end"))) {
            let now = column_now(cx)?;
            followed = now.is_some_and(|(top, _, following)| top == held.len() && following);
            break;
        }
    }
    ensure!(followed, "the reply at the end was not followed: {:?} of {}", column_now(cx)?, rows(cx)?.1.len());
    draw(window, Some(output.join("client-transcript-end.png")), cx)?;
    let worst = times.iter().copied().fold(0., f64::max);
    let mut sorted = times.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    let dropped = times.iter().filter(|t| **t > 1000. / 60.).count();
    let worst_wall = walls.iter().copied().fold(0., f64::max);
    let mut walls_sorted = walls.clone();
    walls_sorted.sort_by(f64::total_cmp);
    let median_wall = walls_sorted[walls_sorted.len() / 2];
    let scroll_report = json!({"rows": seeded, "steps": times.len(), "frames": frames, "worst_frame_ms": (worst * 100.).round() / 100., "median_frame_ms": (median * 100.).round() / 100., "worst_wall_ms": (worst_wall * 100.).round() / 100., "median_wall_ms": (median_wall * 100.).round() / 100., "dropped": dropped, "rows_passed": tops.len(), "rows_drawn_at_top": drawn_at_top, "stayed_while_scrolled_up": true, "followed_at_end": followed});
    ensure!(dropped == 0 && worst <= 1000. / 60., "scrolling 1000 rows took over a frame's CPU time: {scroll_report}");
    // A step that waits without working (a blocking read, a lock) costs no CPU time; the median
    // wall time catches one that every step pays, while a busy machine's stray preemptions do not.
    ensure!(median_wall <= 1000. / 60., "scrolling 1000 rows took over a frame of wall time at the median: {scroll_report}");
    drop(seed_file);
    // Back to the conversation the later sections know.
    window.update(cx, |c, _, _| c.switch_conversation(&agent_name, Some(&old_id)))?;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if rows(cx)?.0 == "ready" && rows(cx)?.1.iter().any(|r| matches!(&r.kind, Kind::User { text, .. } if text == "show tools")) {
            break;
        }
    }
    ensure!(rows(cx)?.1.iter().any(|r| matches!(&r.kind, Kind::User { text, .. } if text == "show tools")), "switching back to {old_id} after the scroll check");
    for s in &splits_above {
        set_ratio(&s.id, s.ratio)?;
    }
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.splits_to(&agent_pane))? == splits_above {
            break;
        }
    }
    draw(window, None, cx)?;
    // Back to the terminal, so the focus checks below start where they did.
    native.call(json!({"op":"post_mouse","kind":"down","point":click}));
    native.call(json!({"op":"post_mouse","kind":"up","point":click}));
    tick(cx, 300).await;
    Ok((Run { connection, layouts, window, native, markers, output }, message_menu_report, scroll_report))
}

/// The spaces sidebar: rows, the context menu, rename, reorder, a pane moved by its header,
/// the hover preview, close and the toggle.
async fn sidebar(run: Run, click: [f64; 2], cx: &mut AsyncApp) -> Result<(Run, String, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // The spaces sidebar (wheel-ynjo.5). Four more spaces join the first session, so its divider
    // heads five tab rows; then each thing the Swift sidebar does is driven here with real events or
    // the client's own entry points, and the layout wheeld broadcasts shows the result.
    let sidebar_state = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.sidebar_json());
    // The window opened with no sidebar (D1); this step shows it below.
    let at_launch = sidebar_state(cx)?;
    ensure!(at_launch["open"] == false && at_launch["shown"] == false, "the first window opened with the sidebar: {}", at_launch["open"]);
    let session_order = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.session_spaces().iter().map(|s| (s.id.clone(), s.name.clone())).collect::<Vec<_>>());
    let (first_session, first_space) = shown(window, cx)?;
    let first_session_id = first_session.clone().ok_or_else(|| anyhow::anyhow!("no session shown"))?;
    let fixture_space = first_space.clone().ok_or_else(|| anyhow::anyhow!("no space shown"))?;
    window.update(cx, |c, _, _| c.set_sidebar(true))?;
    draw(window, None, cx)?;
    let opening = sidebar_state(cx)?;
    let rows_in = |state: &Value| -> Vec<Value> { state["rows"].as_array().into_iter().flatten().filter(|r| r["session"] == first_session_id.as_str()).cloned().collect() };
    ensure!(opening["open"] == true && rows_in(&opening).len() == 1 && opening["sessions"].as_array().is_some_and(|s| s.len() > 1), "the sidebar should open with a divider per session and the fixture's one row under the first: {opening}");
    let grid_left = window.update(cx, |c, _, _| c.grid_area().x)?;
    ensure!(grid_left > wheel_gpui::sidebar::WIDTH, "the grid does not sit right of the sidebar: x {grid_left}");
    let mut made: Vec<String> = vec![];
    for n in 2..=5 {
        let dir = output.join(format!("sidebar-space-{n}"));
        std::fs::create_dir_all(&dir)?;
        let name = format!("sb{n}");
        let (ok, out, err) = run_pumped(&["space", "new", "--dir", &dir.to_string_lossy(), "--name", &name, "--session", &first_session_id], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "wheel space new {name} failed: {err}");
        made.push(out.lines().last().unwrap_or_default().trim().to_owned());
    }
    pump(&mut connection, 800, &mut layouts, window, cx).await?;
    draw(window, None, cx)?;
    let five = sidebar_state(cx)?;
    let row_names: Vec<String> = rows_in(&five).iter().map(|r| r["name"].as_str().unwrap_or_default().to_owned()).collect();
    ensure!(row_names.len() == 5 && row_names[1..] == ["sb2", "sb3", "sb4", "sb5"], "five rows in session order expected: {row_names:?}");
    let first_row = rows_in(&five)[0].clone();
    ensure!(first_row["active"] == true && first_row["panes"] == 6 && first_row["stack"] == 2, "the fixture row should be active, its six panes stacked two tiles deep: {first_row}");
    let rows_y: Vec<f64> = rows_in(&five).iter().map(|r| r["frame"][1].as_f64().unwrap()).collect();
    ensure!(rows_y.windows(2).all(|w| w[1] > w[0]), "rows out of order: {rows_y:?}");
    let row_frame = |state: &Value, id: &str| -> Option<[f64; 4]> {
        state["rows"].as_array()?.iter().find(|r| r["id"] == id).map(|r| [r["frame"][0].as_f64().unwrap(), r["frame"][1].as_f64().unwrap(), r["frame"][2].as_f64().unwrap(), r["frame"][3].as_f64().unwrap()])
    };
    let centre = |f: [f64; 4]| [f[0] + f[2] / 2., f[1] + f[3] / 2.];
    let (sb2, sb3, sb4, sb5) = (made[0].clone(), made[1].clone(), made[2].clone(), made[3].clone());
    // A key as the field gets it, through the same `key()` every real key takes.
    let type_keys = |cx: &mut AsyncApp, keys: &[(&str, Option<&str>)]| -> Result<()> {
        let keys: Vec<gpui::Keystroke> = keys.iter().map(|(key, ch)| gpui::Keystroke { modifiers: gpui::Modifiers::default(), key: (*key).to_owned(), key_char: ch.map(str::to_owned) }).collect();
        press(window, &keys, cx)
    };
    // The context menu opens on a real control-click (what a right press also does) and lists
    // Rename, New Pane, Move to Session ▸ (the other sessions), Little Window and the closes.
    let sb2_at = centre(row_frame(&five, &sb2).unwrap());
    native.call(json!({"op":"post_mouse","kind":"down","point":sb2_at,"control":true}));
    native.call(json!({"op":"post_mouse","kind":"up","point":sb2_at,"control":true}));
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let with_menu = sidebar_state(cx)?;
    let menu_ids: Vec<String> = with_menu["menu"]["items"].as_array().unwrap_or(&vec![]).iter().map(|i| i["id"].as_str().unwrap_or_default().to_owned()).collect();
    let sessions_offered = with_menu["menu"]["items"].as_array().and_then(|i| i.iter().find(|i| i["id"] == "move")).and_then(|m| m["children"].as_array()).is_some_and(|c| c.iter().any(|i| i["id"].as_str().is_some_and(|id| id.starts_with("session:") || id == "new-session")));
    ensure!(with_menu["menu"]["space"] == sb2 && menu_ids.contains(&"rename".to_owned()) && menu_ids.contains(&"close-others".to_owned()) && sessions_offered && !menu_ids.contains(&"left".to_owned()), "the control-click did not open sb2's menu: {}", with_menu["menu"]);
    // Rename…: the row becomes a field; an empty name is refused in place; Return sends the name
    // and the layout broadcast shows it.
    window.update(cx, |c, _, cx| c.run_space_menu("rename", &sb2, cx))?;
    let renaming = sidebar_state(cx)?;
    ensure!(renaming["menu"].is_null() && renaming["renaming"]["space"] == sb2 && renaming["renaming"]["draft"] == "sb2", "Rename did not open the field: {}", renaming["renaming"]);
    type_keys(cx, &[("backspace", None), ("backspace", None), ("backspace", None), ("enter", None)])?;
    let refused = sidebar_state(cx)?;
    ensure!(refused["renaming"]["error"] == "A space needs a name.", "an empty name should be refused in place: {}", refused["renaming"]);
    type_keys(cx, &[("r", Some("r")), ("e", Some("e")), ("n", Some("n")), ("a", Some("a")), ("m", Some("m")), ("e", Some("e")), ("d", Some("d")), ("enter", None)])?;
    pump(&mut connection, 800, &mut layouts, window, cx).await?;
    draw(window, None, cx)?;
    let renamed = sidebar_state(cx)?;
    ensure!(renamed["renaming"].is_null(), "the rename field stayed open: {}", renamed["renaming"]);
    ensure!(session_order(cx)?.iter().any(|(id, name)| id == &sb2 && name == "renamed"), "wheeld did not list the new name: {:?}", session_order(cx)?);
    // Escape cancels a rename and leaves the name alone.
    window.update(cx, |c, _, _| c.begin_rename(&sb3))?;
    type_keys(cx, &[("x", Some("x")), ("escape", None)])?;
    ensure!(sidebar_state(cx)?["renaming"].is_null() && session_order(cx)?.iter().any(|(id, name)| id == &sb3 && name == "sb3"), "Escape did not cancel the rename");
    // Drag to reorder: a real press on sb5's row, moved to the top of the list, shows the bar
    // above the first row and the hint; releasing puts sb5 first.
    let before_drag = sidebar_state(cx)?;
    let from = centre(row_frame(&before_drag, &sb5).unwrap());
    let top = row_frame(&before_drag, &fixture_space).unwrap();
    let to = [top[0] + 20., top[1] + 2.];
    native.call(json!({"op":"post_mouse","kind":"down","point":from}));
    native.call(json!({"op":"post_mouse","kind":"drag","point":[from[0], from[1] - 10.]}));
    native.call(json!({"op":"post_mouse","kind":"drag","point":to}));
    tick(cx, 150).await;
    draw(window, None, cx)?;
    let dragging = sidebar_state(cx)?;
    ensure!(dragging["drag"]["space"] == sb5 && dragging["drag"]["insertion"] == 0 && dragging["drag"]["hint"].as_str().is_some_and(|h| h.starts_with("Place “sb5” here")), "the drag did not aim at the top: {}", dragging["drag"]);
    native.call(json!({"op":"post_mouse","kind":"up","point":to}));
    pump(&mut connection, 1000, &mut layouts, window, cx).await?;
    draw(window, None, cx)?;
    let order_after_drag: Vec<String> = session_order(cx)?.into_iter().map(|(id, _)| id).collect();
    ensure!(order_after_drag.first() == Some(&sb5) && order_after_drag.get(1) == Some(&fixture_space) && sidebar_state(cx)?["drag"].is_null(), "the drop did not put sb5 first: {order_after_drag:?}");
    ensure!(shown(window, cx)?.1.as_deref() == Some(sb5.as_str()), "the press on sb5's row should have shown sb5 (a sidebar selects on the press)");
    // Move Left from the tab's menu, the keyboardless way, puts the fixture space back first.
    window.update(cx, |c, _, cx| c.run_space_menu("left", &format!("tab:{fixture_space}"), cx))?;
    pump(&mut connection, 800, &mut layouts, window, cx).await?;
    ensure!(session_order(cx)?.first().map(|(id, _)| id.clone()) == Some(fixture_space.clone()), "Move Left did not move the fixture space first: {:?}", session_order(cx)?);
    // A pane dragged by its header onto another space's row moves there: sb3's pane, shown and
    // dragged onto sb4's row, lands at the end of sb4, and sb3 keeps one empty pane.
    let sb3_at = centre(row_frame(&sidebar_state(cx)?, &sb3).unwrap());
    native.call(json!({"op":"post_mouse","kind":"down","point":sb3_at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":sb3_at}));
    tick(cx, 200).await;
    draw(window, None, cx)?;
    ensure!(shown(window, cx)?.1.as_deref() == Some(sb3.as_str()), "a click on sb3's row did not show sb3");
    let (sb3_pane, sb3_rect) = window.update(cx, |c, _, _| c.scene().0.first().map(|p| (p.leaf.id.clone(), p.rect)))?.ok_or_else(|| anyhow::anyhow!("sb3 shows no pane"))?;
    let grab = [f64::from(sb3_rect.x + 60.), f64::from(sb3_rect.y + TITLE / 2.)];
    // With the sidebar each pane's title line is in the window's title bar. AppKit must leave that
    // strip to the app, or a press on a pane's handle moves the window (and a posted event, which
    // AppKit's own drag never sees, could not show it).
    let title_bar = window.update(cx, |c, _, _| c.state_json()["title"]["bar"].clone())?;
    ensure!(title_bar["left_to_app"] == true && title_bar["strip"][3].as_f64().is_some_and(|h| h > 0.), "AppKit keeps a title-bar strip it would drag the window from: {title_bar}");
    ensure!(sb3_rect.y < wheel_gpui::header::HEIGHT, "sb3's pane header is not in the title row at {sb3_rect:?}");
    // The strip has no dead part: the margin above the header and the gap right of the sidebar move the window too.
    let margin = [f64::from(sb3_rect.x + 30.), 1.];
    native.call(json!({"op":"post_mouse","kind":"down","point":margin}));
    native.call(json!({"op":"post_mouse","kind":"up","point":margin}));
    tick(cx, 50).await;
    let margin_presses = window.update(cx, |c, _, _| c.state_json()["presses"].clone())?;
    ensure!(margin_presses.as_array().is_some_and(|p| p.iter().any(|p| p == "window drag from title strip")), "a press in the margin above sb3's header did not move the window: presses {margin_presses}");
    // A press on the header's empty part, right of the handle and left of its buttons, is title bar.
    let header_gap = [f64::from(sb3_rect.x + sb3_rect.w * 0.55), grab[1]];
    native.call(json!({"op":"post_mouse","kind":"down","point":header_gap}));
    native.call(json!({"op":"post_mouse","kind":"up","point":header_gap}));
    tick(cx, 50).await;
    let presses = window.update(cx, |c, _, _| c.state_json()["presses"].clone())?;
    let drags = |presses: &Value, who: &str| presses.as_array().map_or(0, |p| p.iter().filter(|p| p.as_str() == Some(who)).count());
    ensure!(drags(&presses, "window drag from title strip") == 2 && sidebar_state(cx)?["pane_drag"].is_null(), "a press on sb3's empty header did not move the window a second time: presses {presses}");
    let sb4_at = centre(row_frame(&sidebar_state(cx)?, &sb4).unwrap());
    native.call(json!({"op":"post_mouse","kind":"down","point":grab}));
    native.call(json!({"op":"post_mouse","kind":"drag","point":[grab[0] - 10., grab[1]]}));
    native.call(json!({"op":"post_mouse","kind":"drag","point":sb4_at}));
    tick(cx, 150).await;
    draw(window, Some(output.join("client-pane-drag.png")), cx)?;
    let pane_dragging = sidebar_state(cx)?;
    let sb4_row = pane_dragging["rows"].as_array().unwrap().iter().find(|r| r["id"] == sb4).cloned().unwrap_or_default();
    let presses = window.update(cx, |c, _, _| c.state_json()["presses"].clone())?;
    ensure!(drags(&presses, "window drag from title strip") == 2, "the press on sb3's handle moved the window: presses {presses}");
    ensure!(presses.as_array().is_some_and(|p| p.iter().filter(|p| p.as_str().is_some_and(|p| p.starts_with(&format!("pane {sb3_pane} at")))).count() >= 2), "the press on sb3's handle never reached the pane (focus): presses {presses}");
    ensure!(pane_dragging["pane_drag"]["pane"] == sb3_pane && sb4_row["pane_over"] == true && pane_dragging["pane_drag"]["hint"].as_str().is_some_and(|h| h.contains("to the end of “sb4”")), "the pane drag did not aim at sb4's row: {}", pane_dragging["pane_drag"]);
    native.call(json!({"op":"post_mouse","kind":"up","point":sb4_at}));
    pump(&mut connection, 1000, &mut layouts, window, cx).await?;
    draw(window, None, cx)?;
    let holder = window.update(cx, |c, _, _| c.sidebar_json()["rows"].as_array().unwrap().iter().map(|r| (r["id"].as_str().unwrap().to_owned(), r["panes"].as_u64().unwrap())).collect::<Vec<_>>())?;
    let pane_space = window.update(cx, |c, _, _| c.state_json()["panes"][sb3_pane.as_str()]["space"].clone())?;
    // sb4's only pane was empty, so wheeld drops it: the moved pane is now sb4's one pane, and sb3, left with none, closes.
    let sb3_listed = session_order(cx)?.iter().any(|(id, _)| id == &sb3);
    ensure!(pane_space == sb4 && holder.iter().any(|(id, n)| id == &sb4 && *n == 1) && !sb3_listed, "the pane did not move to sb4: pane in {pane_space}, rows {holder:?}, sb3 listed {sb3_listed}");
    // The hover preview: a pointer held over the fixture's row opens, after its delay, the card
    // with that space's six panes, the agent pane's last line among them; moving off closes it.
    let fixture_at = centre(row_frame(&sidebar_state(cx)?, &fixture_space).unwrap());
    native.call(json!({"op":"post_mouse","kind":"move","point":fixture_at}));
    let mut preview = Value::Null;
    for _ in 0..8 {
        tick(cx, 100).await;
        draw(window, None, cx)?;
        preview = sidebar_state(cx)?["preview"].clone();
        if !preview.is_null() {
            break;
        }
    }
    ensure!(preview["space"] == fixture_space && preview["panes"].as_array().map(Vec::len) == Some(6), "the preview did not open on the fixture space: {preview}");
    let agent_last = preview["panes"].as_array().unwrap().iter().find(|p| p["kind"] == "agent").map(|p| p["last"].clone()).unwrap_or_default();
    ensure!(agent_last.as_str().is_some_and(|l| !l.is_empty()), "the agent pane's last line is missing from the preview: {preview}");
    pump(&mut connection, 200, &mut layouts, window, cx).await?;
    draw(window, Some(output.join("client-sidebar.png")), cx)?;
    let far = [f64::from(grid_left + 200.), f64::from(TITLE + 300.)];
    native.call(json!({"op":"post_mouse","kind":"move","point":far}));
    tick(cx, 250).await;
    draw(window, None, cx)?;
    ensure!(sidebar_state(cx)?["preview"].is_null(), "the preview stayed open after the pointer left the row");
    // The hovered row's ••• opens its space menu, whose Close closes the space: at once, since
    // nothing runs in sb5 (a space with a shell or an agent asks first; Close Other Spaces below asks).
    let more_at = {
        let s = sidebar_state(cx)?;
        let r = s["rows"].as_array().unwrap().iter().find(|r| r["id"] == sb5).cloned().unwrap();
        [r["more"][0].as_f64().unwrap() + r["more"][2].as_f64().unwrap() / 2., r["more"][1].as_f64().unwrap() + r["more"][3].as_f64().unwrap() / 2.]
    };
    // The button shows only under the pointer.
    native.call(json!({"op":"post_mouse","kind":"move","point":more_at}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"down","point":more_at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":more_at}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    let more_menu = sidebar_state(cx)?["menu"].clone();
    ensure!(more_menu["space"] == sb5 && more_menu["items"].as_array().is_some_and(|i| i.iter().any(|i| i["id"] == "close")), "sb5's ••• did not open its menu: {more_menu}");
    window.update(cx, |c, _, cx| c.run_space_menu("close", &sb5, cx))?;
    // The row goes when wheeld's layout without sb5 arrives.
    let mut sb5_gone = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if !session_order(cx)?.iter().any(|(id, _)| id == &sb5) {
            sb5_gone = true;
            break;
        }
    }
    ensure!(window.update(cx, |c, _, _| c.confirmation.is_none())? && sb5_gone, "sb5 is still listed 10 s after Close from its ••• menu");
    // Move to <the other session> takes a row out of this window's list.
    let second_session_id = std::env::var("WHEEL_CLIENT_SECOND_SESSION")?;
    window.update(cx, |c, _, cx| c.run_space_menu(&format!("session:{second_session_id}"), &sb4, cx))?;
    // The row moves when wheeld's layout with sb4 in the other session arrives.
    let mut second_holds = Value::Null;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        second_holds = window.update(cx, |c, _, _| c.state_json()["sessions"].as_array().unwrap().iter().find(|s| s["id"] == second_session_id).map(|s| s["spaces"].clone()).unwrap_or_default())?;
        if !session_order(cx)?.iter().any(|(id, _)| id == &sb4) && second_holds.as_array().is_some_and(|l| l.last() == Some(&json!(sb4))) {
            break;
        }
    }
    ensure!(!session_order(cx)?.iter().any(|(id, _)| id == &sb4) && second_holds.as_array().is_some_and(|l| l.last() == Some(&json!(sb4))), "sb4 did not move to the end of the other session in 10 s: it holds {second_holds}");
    // The toggle hides the sidebar and the grid takes the width.
    window.update(cx, |c, _, _| c.toggle_sidebar())?;
    draw(window, None, cx)?;
    let hidden_bar = sidebar_state(cx)?;
    ensure!(hidden_bar["open"] == false && window.update(cx, |c, _, _| c.grid_area().x)? == wheel_gpui::racks::desktop::PANE_GAP, "hiding the sidebar should leave a full-width grid, one pane gap in from the edge: {hidden_bar}");
    window.update(cx, |c, _, _| c.toggle_sidebar())?;
    // Close Other Spaces… from the fixture row's menu closes the one left of those made
    // here, at once: nothing runs in it.
    window.update(cx, |c, _, cx| c.run_space_menu("close-others", &fixture_space, cx))?;
    ensure!(window.update(cx, |c, _, _| c.confirmation.is_none())?, "Close Other Spaces asked about a space that runs nothing");
    // The row goes when wheeld's layout without that space arrives.
    let mut left_over: Vec<String> = Vec::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        left_over = session_order(cx)?.into_iter().map(|(id, _)| id).collect();
        if left_over == [fixture_space.clone()] {
            break;
        }
    }
    draw(window, None, cx)?;
    ensure!(left_over == [fixture_space.clone()], "only the fixture space should remain in the first session 10 s after Close Other Spaces: {left_over:?}");
    // Back on the fixture space, as the sections below expect.
    window.update(cx, |c, _, _| c.select_space(&fixture_space))?;
    pump(&mut connection, 500, &mut layouts, window, cx).await?;
    draw(window, None, cx)?;
    ensure!(shown(window, cx)?.1.as_deref() == Some(fixture_space.as_str()), "the fixture space is not shown again");
    let sidebar_report = json!({"rows_with_five": row_names, "menu": menu_ids, "renamed": "renamed", "refusal": refused["renaming"]["error"],
        "drag_hint": dragging["drag"]["hint"], "order_after_drag": order_after_drag, "pane_drag_hint": pane_dragging["pane_drag"]["hint"], "pane_moved_to": pane_space,
        "preview_panes": preview["panes"].as_array().map(Vec::len), "preview_agent_last": agent_last, "closed_by_menu": sb5, "moved_to_other_session": sb4, "left_over": left_over});
    native.call(json!({"op":"post_mouse","kind":"down","point":click}));
    native.call(json!({"op":"post_mouse","kind":"up","point":click}));
    tick(cx, 300).await;
    Ok((Run { connection, layouts, window, native, markers, output }, first_session_id, sidebar_report))
}

/// The title row and the bottom row: commands, the mode menu, the session menu, tabs, the
/// strip and the Usage window.
async fn title_and_bottom_rows(run: Run, first_session_id: String, native_panes: Vec<(String, String)>, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // The title row and the bottom row (wheel-ynjo.6; ADR-0037). The fixture's machine
    // file has `build` (a state command: icon, tint and badge every second) and `vpn` entries and
    // hides the pin; the project's file puts `vpn` on the right with its own command and adds
    // `deploy`, which has none. wheeld reads usage from the fixture's file: two Claude logins, one
    // signed out, and a Codex Pro Lite login.
    let title_state = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.title_json());
    let row_ids = |t: &Value| t["row"].as_array().map(|r| r.iter().filter_map(|c| c["id"].as_str().map(str::to_owned)).collect::<Vec<_>>()).unwrap_or_default();
    let chip_of = |t: &Value, id: &str| t["row"].as_array().and_then(|r| r.iter().find(|c| c["id"] == id).cloned()).unwrap_or(Value::Null);
    let log_has = |cx: &mut AsyncApp, needle: &str| -> Result<bool> { Ok(window.update(cx, |c, _, _| c.state_json()["log"].as_array().is_some_and(|l| l.iter().any(|e| e.as_str().is_some_and(|e| e.contains(needle)))))?) };
    // The sidebar section leaves the sidebar open, and the row holds nothing while it shows.
    window.update(cx, |c, _, _| c.set_sidebar(false))?;
    pump(&mut connection, 200, &mut layouts, window, cx).await?;
    let title = title_state(cx)?;
    draw(window, None, cx)?;
    // Spaces mode: the session pill, a tab per space of the session, new space, More, Agents (the sidebar is closed), the palette, Settings.
    let order = row_ids(&title);
    let tab_ids: Vec<String> = window.update(cx, |c, _, _| c.session_spaces().iter().map(|s| format!("tab-{}", s.id)).collect())?;
    let mut want = vec!["sidebar".to_owned(), "host".to_owned()];
    want.extend(tab_ids);
    want.extend(["new-space", "more", "agents", "palette", "settings"].map(str::to_owned));
    ensure!(order == want, "the Spaces row's order: {order:?}, want {want:?} ({title})");
    let shown_tab = window.update(cx, |c, _, _| c.space_id().map(|s| format!("tab-{s}")))?.unwrap_or_default();
    ensure!(chip_of(&title, &shown_tab)["active"] == true, "the shown space's tab is not marked: {}", chip_of(&title, &shown_tab));
    let frames: Vec<[f64; 4]> = title["row"].as_array().unwrap().iter().map(|c| [c["frame"][0].as_f64().unwrap(), c["frame"][1].as_f64().unwrap(), c["frame"][2].as_f64().unwrap(), c["frame"][3].as_f64().unwrap()]).collect();
    ensure!(frames.windows(2).all(|w| w[0][0] + w[0][2] <= w[1][0] + 0.5), "the row's chips overlap or run out of order: {frames:?}");
    // A real click on the session pill opens the switcher: a section per host with its sessions and the shown one checked, then New Session and Add Remote Host…, the hosts undivided.
    click_chip(window, Hit::Host, cx).await?;
    let switcher = title_state(cx)?["menu"].clone();
    let shown_session_row = window.update(cx, |c, _, _| format!("session:{}:{}", c.server(), c.session_id().unwrap_or_default()))?;
    let switcher_ids: Vec<String> = switcher["rows"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_str().map(str::to_owned)).collect();
    let session_count = window.update(cx, |c, _, _| c.state_json()["sessions"].as_array().map(Vec::len).unwrap_or(0))?;
    let current_row = switcher["rows"].as_array().and_then(|r| r.iter().find(|r| r["id"] == shown_session_row).cloned()).unwrap_or(Value::Null);
    ensure!(switcher["kind"] == "switcher" && current_row["checked"] == true && !switcher_ids.iter().any(|id| id.starts_with("space:")), "the switcher: {switcher}");
    ensure!(switcher_ids.first().is_some_and(|id| id.starts_with("host:")) && switcher_ids.ends_with(&["new-session".to_owned(), "add-server".to_owned()]) && session_count > 0, "the switcher's rows: {switcher}");
    window.update(cx, |c, _, cx| c.key(&gpui::KeyDownEvent { keystroke: wheel_gpui::keymap::KeyChord::parse("escape").unwrap().keystroke(), is_held: false, prefer_character_input: false }, cx))?;
    ensure!(title_state(cx)?["menu"].is_null(), "Esc did not close the switcher");
    // A plugin view (the fixture's `board/main`) takes the window: its script draws over the
    // grid, and an error in its script keeps its last render.
    let address = until_state(&mut connection, &mut layouts, window, "the board view listed", |s| s["modes"]["views"].as_array().is_some_and(|v| v.iter().any(|v| v["plugin"] == "board")), cx).await?["modes"]["views"]
        .as_array().unwrap().iter().find(|v| v["plugin"] == "board").unwrap()["address"].as_str().unwrap().to_owned();
    ensure!(window.update(cx, |c, _, _| c.mode_offered("board/main"))?, "board/main is not an offered mode");
    window.update(cx, |c, _, _| c.set_mode("board/main"))?;
    let board = |s: &Value| s["modes"]["shown_view"]["address"].as_str().map(str::to_owned);
    let shown = until_state(&mut connection, &mut layouts, window, "the board view drawn", |s| board(s).is_some(), cx).await?;
    ensure!(board(&shown).as_deref() == Some(address.as_str()) && !window.update(cx, |c, _, _| c.sidebar_shown())?, "the view shown: {}", shown["modes"]);
    let preview = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.plugin_preview_json(&address));
    let text_of = |p: &Value, text: &str| p["components"].as_array().and_then(|c| c.iter().find(|n| n["text"] == text || n["label"] == text).and_then(|n| n["id"].as_str()).map(str::to_owned));
    let mut drawn = preview(cx)?;
    for _ in 0..50 {
        if text_of(&drawn, "Board 0").is_some() {
            break;
        }
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        drawn = preview(cx)?;
    }
    ensure!(text_of(&drawn, "Board 0").is_some(), "the board view's script drew nothing: {drawn}");
    let row = title_state(cx)?;
    // Not pinned, the board view shows lit in More's slot with the arrow on its corner.
    ensure!(row_ids(&row) == ["view-board/main", "more-arrow", "agents", "palette", "settings"] && chip_of(&row, "view-board/main")["active"] == true
        && chip_of(&row, "view-board/main")["frame"] == chip_of(&title, "more")["frame"], "the row in the board view: {}", row["row"]);
    // Its Map embed gets a shown native slot, as a drawn plugin pane's does.
    let map = |p: &Value| p["embeds"].as_object().into_iter().flatten().find(|(_, v)| v["component"] == "Map").map(|(_, v)| v["slot"]["hidden"].clone());
    for _ in 0..50 {
        if map(&preview(cx)?) == Some(json!(false)) {
            break;
        }
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
    }
    ensure!(map(&preview(cx)?) == Some(json!(false)), "the board view's Map has no shown slot: {}", preview(cx)?["embeds"]);
    draw(window, Some(output.join("client-mode-view.png")), cx)?;
    let button = |p: &Value, label: &str| p["components"].as_array().and_then(|c| c.iter().position(|n| n["text"] == label)).and_then(|i| p["components"][i - 1]["id"].as_str().map(str::to_owned));
    let (add, brk) = (button(&drawn, "Add"), button(&drawn, "Break"));
    ensure!(add.is_some() && brk.is_some(), "the board view's buttons: {drawn}");
    window.update(cx, |c, _, cx| { let ok = c.plugin_press(&address, add.as_deref().unwrap(), cx); cx.notify(); ok })?;
    window.update(cx, |c, _, cx| { let ok = c.plugin_press(&address, brk.as_deref().unwrap(), cx); cx.notify(); ok })?;
    draw(window, Some(output.join("client-mode-view-error.png")), cx)?;
    let broke = preview(cx)?;
    ensure!(broke["error"].as_str().is_some_and(|e| e.contains("board broke")) && text_of(&broke, "Board 1").is_some(), "the broken view lost its last render or its error: {broke}");
    ensure!(row_ids(&title_state(cx)?) == ["view-board/main", "more-arrow", "agents", "palette", "settings"], "the row moved when the view broke: {}", title_state(cx)?["row"]);
    // The lit button returns to Spaces and the view's script ends.
    click_chip(window, Hit::View("board/main".into()), cx).await?;
    ensure!(title_state(cx)?["mode"] == "spaces" && preview(cx)?.is_null() && row_ids(&title_state(cx)?) == order, "the lit board button did not take the view back to Spaces: {}", title_state(cx)?["mode"]);
    // ⌥⌘1's Show Spaces takes the window to Spaces too.
    ensure!(window.update(cx, |c, _, _| c.action_enabled("mode-spaces"))?, "mode-spaces is disabled");
    window.update(cx, |c, _, cx| c.run_action("mode-spaces", cx))?;
    draw(window, None, cx)?;
    ensure!(title_state(cx)?["mode"] == "spaces", "mode-spaces left the mode at {}", title_state(cx)?["mode"]);
    // The pin (through the client's own entry point).
    window.update(cx, |c, _, _| c.set_pinned(true))?;
    ensure!(title_state(cx)?["pinned"] == true && log_has(cx, " pinned")?, "the pin did not take");
    window.update(cx, |c, _, _| c.set_pinned(false))?;
    ensure!(title_state(cx)?["pinned"] == false && log_has(cx, " unpinned")?, "the pin did not come off");
    window.update(cx, |c, _, _| c.set_mode("spaces"))?;
    window.update(cx, |c, _, _| c.set_sidebar(true))?;
    draw(window, None, cx)?;
    let tabs = title_state(cx)?;
    // The bottom row: the badge, and the strip from the fixture's readings (the folder label prints
    // for Claude's two logins, not for Codex's one; the signed-out login shows its note).
    ensure!(tabs["connection_badge"] == "Connected to wheeld", "the badge: {}", tabs["connection_badge"]);
    let usage = window.update(cx, |c, _, _| c.usage_json())?;
    let strip_rows = usage["strip"].as_array().cloned().unwrap_or_default();
    let summary: Vec<String> = strip_rows.iter().map(|e| format!("{} {} {}|{} {}", e["agent"].as_str().unwrap_or("?"), e["account"].as_str().unwrap_or("-"),
        e["top"].as_str().unwrap_or("?"), e["bottom"].as_str().unwrap_or(""),
        e["lines"].as_array().map(|r| r.iter().map(|w| format!("{}={}", w["label"].as_str().unwrap_or("?"), w["pct"].as_str().unwrap_or("?"))).collect::<Vec<_>>().join(" ")).unwrap_or_default())).collect();
    ensure!(summary == ["claude .claude .claude| 5h=3% weekly=86%", "claude .claude-work .claude-work| ", "codex .codex-work Codex| weekly=92%"], "the strip: {summary:?} ({usage})");
    ensure!(strip_rows[1]["warn"].as_str().is_some_and(|n| n.starts_with("signed out")), "the signed-out login's note: {}", strip_rows[1]);
    // The Usage window; Full on Claude's weekly window writes `usage.meters` for every Claude login
    // and the strip's row gains its pace tick and reset clock.
    window.update(cx, |c, _, _| c.open_usage())?;
    draw(window, None, cx)?;
    ensure!(window.update(cx, |c, _, _| c.usage_open)?, "the Usage window did not open");
    window.update(cx, |c, _, _| c.set_meter("claude", "weekly", Some(wheel_proto::UsageMeterLevel::Full)))?;
    let mut meters: Vec<Value> = vec![];
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        meters = window.update(cx, |c, _, _| c.usage_json()["meters"].as_array().cloned().unwrap_or_default())?;
        if meters.iter().any(|m| m == "claude:weekly:full") {
            break;
        }
    }
    ensure!(meters == ["claude:5h:meter", "claude:weekly:full", "codex:5h:meter", "codex:weekly:meter"], "usage.meters after Full: {meters:?}");
    draw(window, Some(output.join("client-usage.png")), cx)?;
    let full_row = window.update(cx, |c, _, _| c.usage_json()["strip"][0]["lines"][1].clone())?;
    ensure!(full_row["tick"] == true && full_row["countdown"].as_str().is_some_and(|c| !c.is_empty()), "the full row: {full_row}");
    window.update(cx, |c, _, _| c.set_meter("claude", "weekly", Some(wheel_proto::UsageMeterLevel::Meter)))?;
    pump(&mut connection, 600, &mut layouts, window, cx).await?;
    window.update(cx, |c, _, cx| c.key(&gpui::KeyDownEvent { keystroke: wheel_gpui::keymap::KeyChord::parse("escape").unwrap().keystroke(), is_held: false, prefer_character_input: false }, cx))?;
    draw(window, None, cx)?;
    ensure!(!window.update(cx, |c, _, _| c.usage_open)?, "Esc did not close the Usage window");
    // The bottom row needed the sidebar; the sections after this one read the title row, which the sidebar empties.
    window.update(cx, |c, _, _| c.set_sidebar(false))?;
    draw(window, None, cx)?;
    let title_report = json!({"order": order, "switcher": switcher_ids,
        "badge": tabs["connection_badge"], "strip": summary, "meters_after_full": meters, "full_row": full_row});
    Ok((Run { connection, layouts, window, native, markers, output }, title_report))
}

/// A second window with its own connection, restored windows, and a space dragged between
/// windows and onto the desktop.
async fn second_window_and_space_drags(run: Run, saved_file: PathBuf, native_panes: Vec<(String, String)>, webs: Vec<&String>, cx: &mut AsyncApp) -> Result<(Run, Value, Option<String>, Option<String>, Vec<(String, Option<String>, Option<String>, Option<String>)>, bool, Value, ClientWindow, String, std::rc::Rc<Native>, String, String, Vec<f32>, Vec<f32>, String, PathBuf, [f64; 2], Value, Value, (Vec<String>, Vec<String>), (f32, f32), String, Option<String>, Vec<f32>, Value, (f32, f32), (f32, f32), Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let drag_lines = |h: ClientWindow, cx: &mut AsyncApp| -> Result<Vec<String>> { Ok(h.update(cx, |c, _, _| c.toast_log.iter().filter(|l| l.contains("space drag") || l.contains("little window") || l.contains("layout")).rev().take(12).cloned().collect())?) };
    let row_frame = |state: &Value, id: &str| -> Option<[f64; 4]> {
        state["rows"].as_array()?.iter().find(|r| r["id"] == id).map(|r| [r["frame"][0].as_f64().unwrap(), r["frame"][1].as_f64().unwrap(), r["frame"][2].as_f64().unwrap(), r["frame"][3].as_f64().unwrap()])
    };
    let centre = |f: [f64; 4]| [f[0] + f[2] / 2., f[1] + f[3] / 2.];
    // Sessions and windows. The fixture holds two sessions; this window shows the first.
    let (first_session, first_space) = shown(window, cx)?;
    let (second_session, second_space) = (std::env::var("WHEEL_CLIENT_SECOND_SESSION")?, std::env::var("WHEEL_CLIENT_SECOND_SPACE")?);
    let id1 = window.update(cx, |c, _, _| c.window_id().to_owned())?;
    // The row holds nothing while the sidebar shows, and the agents section leaves it shown.
    window.update(cx, |c, _, _| c.set_sidebar(false))?;
    draw(window, None, cx)?;
    let chips_first = window.update(cx, |c, _, _| c.header_chips())?;
    ensure!(chips_first.iter().any(|c| c.hit == Hit::Host) && chips_first.iter().any(|c| matches!(c.hit, Hit::Tab(_))), "the title row lacks the session pill or the tabs: {chips_first:?}");
    reported(&id1, "the first session", |w| w.1 == first_session && w.2 == first_space, cx).await?;
    switch_session(window, &second_session, cx).await?;
    let on_second = shown(window, cx)?;
    ensure!(on_second == (Some(second_session.clone()), Some(second_space.clone())), "clicking the second session shows {on_second:?}");
    reported(&id1, "the second session and its space", |w| w.1.as_deref() == Some(second_session.as_str()) && w.2.as_deref() == Some(second_space.as_str()), cx).await?;
    let hidden_native = wait(&native, "the first space's views hidden", |st| native_panes.iter().all(|(id, _)| st["panes"][id.as_str()]["hidden"] == true), cx).await?;
    draw(window, Some(output.join("client-second-session.png")), cx)?;
    switch_session(window, first_session.as_deref().unwrap(), cx).await?;
    ensure!(shown(window, cx)? == (first_session.clone(), first_space.clone()), "clicking the first session did not come back");
    wait(&native, "the first space's views shown again", |st| native_panes.iter().all(|(id, _)| st["panes"][id.as_str()]["hidden"] == false), cx).await?;
    // New Window opens a second window with a connection of its own, showing the same space.
    // A drag's chip and card are app windows too; only the main windows count.
    let before_windows = cx.update(|app| app.windows().into_iter().filter_map(|window| ClientWindow::from_any(window, app)).count());
    window.update(cx, |c, _, cx| c.run_action("new-window", cx))?;
    for _ in 0..3 {
        tick(cx, 100).await;
        draw(window, None, cx)?;
    }
    let windows: Vec<ClientWindow> = cx.update(|app| app.windows().into_iter().filter_map(|window| ClientWindow::from_any(window, app)).collect());
    ensure!(windows.len() == before_windows + 1, "New Window opened no window: {before_windows} -> {}", windows.len());
    let second = *windows.iter().find(|w| w.window_id() != window.window_id()).unwrap();
    let id2 = second.update(cx, |c, _, _| c.window_id().to_owned())?;
    ensure!(id1 != id2, "two windows share the id {id1}");
    let native2 = second.update(cx, |c, _, _| c.native())?;
    let mut opened = false;
    for _ in 0..100 {
        draw(second, None, cx)?;
        if native2.status()["panes"].as_object().is_some_and(|p| native_panes.iter().all(|(id, _)| p.contains_key(id))) {
            opened = true;
            break;
        }
        tick(cx, 100).await;
    }
    ensure!(opened, "the second window never opened the space's views: {}", native2.status());
    ensure!(shown(second, cx)? == (first_session.clone(), first_space.clone()), "the second window shows {:?}", shown(second, cx)?);
    wait(&native2, "the second window's pages and terminals", |st| webs.iter().all(|w| web_ready(st, w)), cx).await?;
    let (s1, s2) = (native.status(), native2.status());
    let distinct = native_panes.iter().all(|(id, _)| identity(&s1, id) != identity(&s2, id));
    ensure!(distinct, "the two windows share native views");
    // Each window shows its own session: the second goes to the second session, the first stays.
    switch_session(second, &second_session, cx).await?;
    ensure!(shown(second, cx)?.0.as_deref() == Some(second_session.as_str()) && shown(window, cx)?.0 == first_session, "windows moved together: {:?} {:?}", shown(window, cx)?, shown(second, cx)?);
    reported(&id2, "the second window on the second session", |w| w.1.as_deref() == Some(second_session.as_str()), cx).await?;
    reported(&id1, "the first window still on the first session", |w| w.1 == first_session, cx).await?;
    draw(second, Some(output.join("client-second-window.png")), cx)?;
    draw(window, Some(output.join("client-first-window.png")), cx)?;
    let both = reported_views()?;
    // A space dragged between windows (wheel-ynjo.7.5.2; SpaceDrag.swift, SpaceDropping.swift):
    // window 2 moves beside window 1, a new space in window 1's session is dragged by a real
    // press onto window 2's sidebar, then from there onto the desktop, then onto a popover card.
    let frame_of = |n: &Native| -> Vec<f32> { wheel_gpui::appkit::window::frame(n.ns_view()).map(|p| p.frame.iter().map(|v| *v as f32).collect()).unwrap_or_default() };
    let f1 = frame_of(&native);
    wheel_gpui::appkit::window::move_to(native2.ns_view(), [f64::from(f1[0] + f1[2] + 200.), f64::from(f1[1])]);
    let mut f2 = vec![];
    for _ in 0..20 {
        tick(cx, 100).await;
        f2 = frame_of(&native2);
        if f2.len() == 4 && f2[0] >= f1[0] + f1[2] {
            break;
        }
    }
    ensure!(f1.len() == 4 && f2.len() == 4 && f2[0] >= f1[0] + f1[2] + 150., "window 2 did not move beside window 1: {f1:?} {f2:?}");
    // Windows restored at launch (wheel-ynjo.7.5.3; AppModel.openLaunchWindows, WindowManager's
    // saved frames): the file names both windows with their sessions and frames; opening what it
    // saved, as launch does, opens two windows there; with the setting off, one.
    // Beside window 1, window 2 may be off this machine's screen, where it has no display to
    // save: for the restore it moves to a place on screen, then back.
    wheel_gpui::appkit::window::move_to(native2.ns_view(), [f64::from(f1[0] + 160.), f64::from(f1[1] + 90.)]);
    let mut f2_on = vec![];
    for _ in 0..20 {
        tick(cx, 100).await;
        f2_on = frame_of(&native2);
        if f2_on.len() == 4 && (f2_on[0] - (f1[0] + 160.)).abs() <= 1. {
            break;
        }
    }
    ensure!(f2_on.len() == 4 && (f2_on[0] - (f1[0] + 160.)).abs() <= 1., "window 2 did not move onto the screen for the restore: {f2_on:?}");
    let restore = restore_check(&saved_file, (&f1, &f2_on), (&first_session, &second_session), (window, second), first_space.as_deref(), cx).await?;
    wheel_gpui::appkit::window::move_to(native2.ns_view(), [f64::from(f2[0]), f64::from(f2[1])]);
    for _ in 0..20 {
        tick(cx, 100).await;
        if frame_of(&native2).first().is_some_and(|x| (x - f2[0]).abs() <= 1.) {
            break;
        }
    }
    ensure!(frame_of(&native2).first().is_some_and(|x| (x - f2[0]).abs() <= 1.), "window 2 did not move back beside window 1: {:?}", frame_of(&native2));
    let drag_dir = std::env::temp_dir().join(format!("wheel-gpui-space-drag-{}", std::process::id()));
    std::fs::create_dir_all(&drag_dir)?;
    let (ok, out, err) = run_pumped(&["space", "new", "--dir", &drag_dir.to_string_lossy(), "--name", "dragged"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space new for the drag failed: {err}");
    let dragged = out.trim().to_owned();
    // The app's server directory offers to run window commands, `space move` into a window among
    // them; it stays for `window_commands` and the server restart.
    let local = Endpoint::new(&default_url(), &default_token_file())?;
    cx.update(|cx| wheel_gpui::directory::start(cx, local, true));
    pump(&mut connection, 1000, &mut layouts, window, cx).await?;
    let (ok, out, err) = run_pumped(&["space", "move", &dragged, &id1], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space move to window 1 failed: {err} {out}");
    let spaces_of = |c: &Client, session: &str| -> Vec<String> { c.layout_lists().0.into_iter().find(|s| s.id == session).map(|s| s.spaces).unwrap_or_default() };
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        draw(second, None, cx)?;
        if window.update(cx, |c, _, _| c.sidebar_json()["rows"].as_array().is_some_and(|r| r.iter().any(|r| r["id"] == dragged)))? {
            break;
        }
    }
    // The sidebar is optional and a new window opens without it; the drag goes from one window's
    // sidebar to the other's, so both show theirs.
    for w in [window, second] {
        w.update(cx, |c, _, _| c.set_sidebar(true))?;
        draw(w, None, cx)?;
    }
    let rows1 = window.update(cx, |c, _, _| c.sidebar_json())?;
    let from = centre(row_frame(&rows1, &dragged).ok_or_else(|| anyhow::anyhow!("window 1's sidebar has no row for {dragged}: {}", rows1["rows"]))?);
    let rows2 = second.update(cx, |c, _, _| c.sidebar_json())?;
    let top2 = rows2["rows"].as_array().and_then(|r| r.iter().find(|r| r["session"] == second_session.as_str())).and_then(|r| r["frame"].as_array()).map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.) as f32).collect::<Vec<_>>()).unwrap_or_default();
    ensure!(top2.len() == 4, "window 2's sidebar has no row under {second_session}'s divider: {}", rows2["rows"]);
    // Window 2's first row's top edge, on screen, then in window 1's own coordinates.
    let aim = (f2[0] + top2[0] + 20., f2[1] + top2[1] + 2.);
    let local1 = [f64::from(aim.0 - f1[0]), f64::from(aim.1 - f1[1])];
    native.call(json!({"op":"post_mouse","kind":"down","point":from}));
    native.call(json!({"op":"post_mouse","kind":"drag","point":[from[0], from[1] - 10.]}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":local1}));
    tick(cx, 150).await;
    draw(window, None, cx)?;
    draw(second, Some(output.join("client-space-drag-window.png")), cx)?;
    let over_window = window.update(cx, |c, _, _| c.sidebar_json()["drag"].clone())?;
    let window2_sees = second.update(cx, |c, _, _| c.sidebar_json())?["hovered"].clone();
    let window1_chip = window.update(cx, |c, _, _| c.sidebar_json()["hovered"]["chip"].clone())?;
    ensure!(over_window["target"] == json!(format!("sidebar of {id2} at 0 of session {second_session}")) && over_window["hint"].as_str().is_some_and(|h| h.starts_with("Place “dragged” here in “"))
        && over_window["measured"]["windows"].as_array().map(Vec::len) == Some(2),
        "the drag from window 1 did not aim at window 2's sidebar: {over_window}; window 1 at {f1:?}, window 2 at {f2:?}, aimed at {aim:?}");
    ensure!(window2_sees["insertion"] == 0 && window2_sees["chip"].is_array() && window1_chip.is_null(), "window 2 does not draw the bar and the chip: it sees {window2_sees}, window 1's chip {window1_chip}");
    // The chip is a window of its own beside the pointer (DragChipWindow), kept on the pointer's
    // screen, and the window under the pointer draws none of its own; its frame is measured
    // through the pane host, since a hidden check orders no window front.
    let floats = |cx: &mut AsyncApp| cx.update(|_| wheel_gpui::view::float::state());
    let rect4 = |v: &Value| -> Vec<f32> { v.as_array().map(|a| a.iter().map(|n| n.as_f64().unwrap_or(0.) as f32).collect()).unwrap_or_default() };
    let near = |a: &[f32], b: &[f32]| a.len() == 4 && b.len() == 4 && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1.);
    let mut chip_over_window = Value::Null;
    for _ in 0..20 {
        tick(cx, 100).await;
        chip_over_window = floats(cx)["chip"].clone();
        if chip_over_window["shown"] == true && near(&rect4(&chip_over_window["frame"]), &rect4(&chip_over_window["asked"])) {
            break;
        }
    }
    let chip_asked = rect4(&chip_over_window["asked"]);
    let aim_screen = rect4(&json!(wheel_gpui::appkit::window::screen_at([f64::from(aim.0), f64::from(aim.1)])));
    ensure!(chip_asked.len() == 4 && aim_screen.len() == 4, "no chip window over window 2's sidebar: {chip_over_window}, screen {aim_screen:?}");
    let chip_expect = wheel_gpui::sidebar::chip_origin(aim.0, aim.1, (chip_asked[2], chip_asked[3]), wheel_gpui::layout::Rect { x: aim_screen[0], y: aim_screen[1], w: aim_screen[2], h: aim_screen[3] });
    ensure!(chip_over_window["shown"] == true && chip_over_window["text"] == "dragged" && (chip_asked[0] - chip_expect.0).abs() <= 1. && (chip_asked[1] - chip_expect.1).abs() <= 1.
        && near(&rect4(&chip_over_window["frame"]), &chip_asked) && window2_sees["floating"] == true && floats(cx)["card"]["shown"] != true,
        "the chip window does not follow the pointer at {aim:?}: {chip_over_window}, expected its top left at {chip_expect:?} on the screen {aim_screen:?}; window 2 sees {window2_sees}");
    native.call(json!({"op":"post_mouse","kind":"up","point":local1}));
    let mut moved_over = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(second, None, cx)?;
        // Both windows hear wheeld's layout, each on its own connection.
        if second.update(cx, |c, _, _| spaces_of(c, &second_session).first() == Some(&dragged) && c.space_id() == Some(dragged.as_str()))?
            && window.update(cx, |c, _, _| spaces_of(c, &second_session).first() == Some(&dragged))?
        {
            moved_over = true;
            break;
        }
    }
    let after_window = window.update(cx, |c, _, _| (spaces_of(c, &second_session), spaces_of(c, first_session.as_deref().unwrap_or_default())))?;
    ensure!(moved_over && !after_window.1.contains(&dragged), "the drop on window 2's sidebar left {dragged} in {after_window:?}; window 2 shows {:?} and its layout holds {:?}; window 1 logged {:?}; window 2 logged {:?}",
        shown(second, cx)?, second.update(cx, |c, _, _| (spaces_of(c, &second_session), spaces_of(c, first_session.as_deref().unwrap_or_default())))?, drag_lines(window, cx)?, drag_lines(second, cx)?);
    ensure!(window.update(cx, |c, _, _| c.sidebar_json()["hovered"].is_null())? && second.update(cx, |c, _, _| c.sidebar_json())?["hovered"].is_null(), "the drag stayed drawn after the drop");
    // From window 2 onto the desktop between the windows: a little window opens on the space,
    // centred on the drop.
    let rows2 = second.update(cx, |c, _, _| c.sidebar_json())?;
    let from2 = centre(row_frame(&rows2, &dragged).ok_or_else(|| anyhow::anyhow!("window 2's sidebar has no row for {dragged}"))?);
    let desk = (f1[0] + f1[2] + 100., f2[1] + 300.);
    let local2 = [f64::from(desk.0 - f2[0]), f64::from(desk.1 - f2[1])];
    native2.call(json!({"op":"post_mouse","kind":"down","point":from2}));
    native2.call(json!({"op":"post_mouse","kind":"drag","point":[from2[0], from2[1] + 10.]}));
    tick(cx, 100).await;
    draw(second, None, cx)?;
    native2.call(json!({"op":"post_mouse","kind":"drag","point":local2}));
    tick(cx, 150).await;
    draw(second, None, cx)?;
    let over_desk = second.update(cx, |c, _, _| c.sidebar_json())?["drag"].clone();
    ensure!(over_desk["target"] == "the desktop" && over_desk["hint"] == "Release to open “dragged” in a little window" && over_desk["screen"] == json!([desk.0, desk.1]),
        "the drag from window 2 did not aim at the desktop at {desk:?}: {over_desk}");
    // Over the desktop the preview card replaces the chip, centred on the pointer (DesktopDropOverlay).
    let card_expect = wheel_gpui::sidebar::card_frame(desk.0, desk.1);
    let card_expect = [card_expect.x, card_expect.y, card_expect.w, card_expect.h];
    let mut over_desk_floats = Value::Null;
    for _ in 0..20 {
        tick(cx, 100).await;
        over_desk_floats = floats(cx);
        if over_desk_floats["card"]["shown"] == true && near(&rect4(&over_desk_floats["card"]["frame"]), &card_expect) {
            break;
        }
    }
    ensure!(over_desk_floats["card"]["shown"] == true && over_desk_floats["card"]["text"] == "dragged" && near(&rect4(&over_desk_floats["card"]["asked"]), &card_expect)
        && near(&rect4(&over_desk_floats["card"]["frame"]), &card_expect) && over_desk_floats["chip"]["shown"] == false,
        "over the desktop at {desk:?} the card is not at {card_expect:?} with the chip hidden: {over_desk_floats}");
    if let Some(card_window) = cx.update(|_| wheel_gpui::view::float::card_window()) {
        let _ = card_window.update(cx, |_, w, cx| -> Result<()> {
            w.draw(cx).clear();
            w.render_to_image()?.save(output.join("client-space-drag-desk-card.png"))?;
            Ok(())
        });
    }
    native2.call(json!({"op":"post_mouse","kind":"up","point":local2}));
    let mut little = None;
    for _ in 0..30 {
        tick(cx, 100).await;
        little = cx.update(|_| wheel_gpui::windows::with(|r| r.little_showing(wheel_gpui::daemon::LOCAL, &dragged).map(|l| (l.id.clone(), l.owner.clone()))));
        if little.is_some() {
            break;
        }
    }
    let (little_id, little_owner) = little.ok_or_else(|| anyhow::anyhow!("the drop on the desktop opened no little window for {dragged}"))?;
    let after_drop_floats = floats(cx);
    ensure!(after_drop_floats["card"]["shown"] == false && after_drop_floats["chip"]["shown"] == false, "the card or the chip stayed up after the drop: {after_drop_floats}");
    let little_handle = cx.update(|_| wheel_gpui::window_handle(&little_id)).ok_or_else(|| anyhow::anyhow!("no handle for little window {little_id}"))?;
    let little_native = little_handle.update(cx, |c, _, _| c.native())?;
    let expect = (desk.0 - 240., desk.1 - 165.);
    let mut little_frame = vec![];
    for _ in 0..20 {
        draw(little_handle, None, cx)?;
        tick(cx, 100).await;
        little_frame = frame_of(&little_native);
        if little_frame.len() == 4 && (little_frame[0] - expect.0).abs() < 2. && (little_frame[1] - expect.1).abs() < 2. {
            break;
        }
    }
    ensure!(little_frame.len() == 4 && (little_frame[0] - expect.0).abs() < 2. && (little_frame[1] - expect.1).abs() < 2. && little_owner.as_deref() == Some(id2.as_str()),
        "the little window is at {little_frame:?}, owned by {little_owner:?}; expected its top left at {expect:?}, owned by {id2}");
    draw(little_handle, Some(output.join("client-space-drag-little.png")), cx)?;
    little_handle.update(cx, |c, _, _| c.little_back())?;
    for _ in 0..30 {
        draw(little_handle, None, cx).ok();
        tick(cx, 100).await;
        if cx.update(|_| wheel_gpui::window_handle(&little_id)).is_none() {
            break;
        }
    }
    ensure!(cx.update(|_| wheel_gpui::window_handle(&little_id)).is_none(), "the little window {little_id} did not close");
    Ok((Run { connection, layouts, window, native, markers, output }, restore, first_session, first_space, both, distinct, hidden_native, second, second_session, native2, id1, id2, f1, f2, dragged, drag_dir, from2, over_window, window2_sees, after_window, desk, little_id, little_owner, little_frame, over_desk_floats, aim, chip_expect, chip_over_window))
}

/// A space dragged onto the menu bar popover's session card.
async fn space_drag_to_popover(run: Run, dragged: String, f2: Vec<f32>, first_session: Option<String>, from2: [f64; 2], native2: std::rc::Rc<Native>, second: ClientWindow, cx: &mut AsyncApp) -> Result<(Run, wheel_gpui::sidebar::DropCard, Value, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let spaces_of = |c: &Client, session: &str| -> Vec<String> { c.layout_lists().0.into_iter().find(|s| s.id == session).map(|s| s.spaces).unwrap_or_default() };
    // From window 2 onto the first session's card in the menu bar popover, which is in front of
    // window 1: the space goes first in that session.
    let menu = app_menu_bar(cx)?;
    cx.update(|cx| menu.update(cx, |m, _| m.press_item()));
    let mut popover = None;
    for _ in 0..50 {
        tick(cx, 100).await;
        popover = menu.update(cx, |m, _| m.popover());
        if popover.is_some() {
            break;
        }
    }
    let popover_any: gpui::AnyWindowHandle = popover.ok_or_else(|| anyhow::anyhow!("the popover did not open for the card drop"))?.into();
    let first_card = first_session.clone().unwrap_or_default();
    let mut cards = None;
    for _ in 0..30 {
        let _ = popover_any.update(cx, |_, w, cx| w.draw(cx).clear());
        tick(cx, 100).await;
        cards = cx.update(|cx| menu.read(cx).drop_popover(cx)).filter(|p| p.cards.iter().any(|c| c.session == first_card && !c.rows.is_empty()));
        if cards.is_some() {
            break;
        }
    }
    let cards = cards.ok_or_else(|| anyhow::anyhow!("the popover never measured the first session's card"))?;
    let card = cards.cards.iter().find(|c| c.session == first_card).unwrap().clone();
    let on_card = (card.rows[0].x + 20., card.rows[0].y + 2.);
    let local_card = [f64::from(on_card.0 - f2[0]), f64::from(on_card.1 - f2[1])];
    native2.call(json!({"op":"post_mouse","kind":"down","point":from2}));
    native2.call(json!({"op":"post_mouse","kind":"drag","point":[from2[0], from2[1] + 10.]}));
    tick(cx, 100).await;
    draw(second, None, cx)?;
    native2.call(json!({"op":"post_mouse","kind":"drag","point":local_card}));
    tick(cx, 150).await;
    draw(second, None, cx)?;
    let _ = popover_any.update(cx, |_, w, cx| -> Result<()> {
        w.draw(cx).clear();
        w.render_to_image()?.save(output.join("client-space-drag-card.png"))?;
        Ok(())
    });
    let over_card = second.update(cx, |c, _, _| c.sidebar_json())?["drag"].clone();
    ensure!(over_card["target"] == json!(format!("card of session {first_card} at 0")) && over_card["measured"]["popover"].as_u64().is_some_and(|n| n >= 2),
        "the drag from window 2 did not aim at the first session's card at {on_card:?} (popover {:?}): {over_card}", cards.frame);
    let card_hint = over_card["hint"].clone();
    native2.call(json!({"op":"post_mouse","kind":"up","point":local_card}));
    let mut on_first = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| spaces_of(c, &first_card).first() == Some(&dragged))? {
            on_first = true;
            break;
        }
    }
    ensure!(on_first, "the drop on the card left the first session with {:?}", window.update(cx, |c, _, _| spaces_of(c, &first_card))?);
    cx.update(|cx| menu.update(cx, |m, cx| m.toggle_popover(None, cx)));
    Ok((Run { connection, layouts, window, native, markers, output }, card, card_hint, over_card))
}

/// A pane dragged by its header out of its window, and the second window closing.
async fn pane_drag_out_of_window(run: Run, f1: Vec<f32>, f2: Vec<f32>, id1: String, id2: String, second: ClientWindow, native2: std::rc::Rc<Native>, second_session: String, first_space: Option<String>, dragged: String, drag_dir: PathBuf, native_panes: Vec<(String, String)>, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let row_frame = |state: &Value, id: &str| -> Option<[f64; 4]> {
        state["rows"].as_array()?.iter().find(|r| r["id"] == id).map(|r| [r["frame"][0].as_f64().unwrap(), r["frame"][1].as_f64().unwrap(), r["frame"][2].as_f64().unwrap(), r["frame"][3].as_f64().unwrap()])
    };
    let floats = |cx: &mut AsyncApp| cx.update(|_| wheel_gpui::view::float::state());
    let spaces_of = |c: &Client, session: &str| -> Vec<String> { c.layout_lists().0.into_iter().find(|s| s.id == session).map(|s| s.spaces).unwrap_or_default() };
    let frame_of = |n: &Native| -> Vec<f32> { wheel_gpui::appkit::window::frame(n.ns_view()).map(|p| p.frame.iter().map(|v| *v as f32).collect()).unwrap_or_default() };
    // A pane dragged by its header out of its window (wheel-ynjo.8.3; PaneMove.swift's awayTarget,
    // armHold, dropAway): from a space of window 1 onto a row of window 2, held there until
    // window 2 shows that space, then onto a side of a pane in it; from window 2 onto the
    // desktop, where it moves into a new space in a little window; and from there onto window
    // 1's sidebar room, where it moves into a new space of window 1's session.
    let mut pane_away = {
        let grid_of = |c: &Client| -> Vec<(String, wheel_gpui::layout::Rect)> { c.layers().first().map(|l| l.leaves.iter().map(|p| (p.leaf.id.clone(), p.rect)).collect()).unwrap_or_default() };
        let holding = |c: &Client, pane: &str| -> Option<String> { c.layout_lists().1.into_iter().find(|s| s.site_of(pane).is_some()).map(|s| s.id) };
        let pane_lines = |h: ClientWindow, cx: &mut AsyncApp| -> Result<Vec<String>> { Ok(h.update(cx, |c, _, _| c.toast_log.iter().filter(|l| l.contains("pane drag") || l.contains("little window")).rev().take(12).cloned().collect())?) };
        let pane_dir = std::env::temp_dir().join(format!("wheel-gpui-pane-away-{}", std::process::id()));
        std::fs::create_dir_all(&pane_dir)?;
        let (ok, out, err) = run_pumped(&["space", "new", "--dir", &pane_dir.to_string_lossy(), "--name", "paneaway"], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "wheel space new for the pane drag failed: {err}");
        let away_space = out.trim().to_owned();
        let (ok, out, err) = run_pumped(&["space", "move", &away_space, &id1], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "wheel space move of the pane's space to window 1 failed: {err} {out}");
        let mut moved_pane = None;
        for _ in 0..50 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            window.update(cx, |c, _, cx| {
                c.select_space(&away_space);
                cx.notify();
            })?;
            draw(window, None, cx)?;
            moved_pane = window.update(cx, |c, _, _| (c.space_id() == Some(away_space.as_str())).then(|| grid_of(c)).and_then(|g| g.first().cloned()))?;
            if moved_pane.is_some() {
                break;
            }
        }
        let (moved, moved_rect) = moved_pane.ok_or_else(|| anyhow::anyhow!("window 1 never showed {away_space} with a pane"))?;
        let label = window.update(cx, |c, _, _| c.layout_lists().1.iter().flat_map(|s| s.shown()).find(|l| l.id == moved).map(|l| c.pane_label(l)))?.unwrap_or_default();
        let shown2 = second.update(cx, |c, _, _| c.space_id().map(str::to_owned))?;
        let candidates: Vec<String> = second.update(cx, |c, _, _| spaces_of(c, &second_session))?.into_iter().filter(|s| Some(s) != shown2.as_ref()).collect();
        let held = candidates.iter().find(|s| **s == dragged).or(candidates.first()).cloned().ok_or_else(|| anyhow::anyhow!("the second session has no space window 2 does not show"))?;
        let rows2 = second.update(cx, |c, _, _| c.sidebar_json())?;
        let row_held = row_frame(&rows2, &held).ok_or_else(|| anyhow::anyhow!("window 2's sidebar has no row for {held}"))?;
        let on_row = (f2[0] + row_held[0] as f32 + 20., f2[1] + row_held[1] as f32 + 5.);
        let local_row = [f64::from(on_row.0 - f1[0]), f64::from(on_row.1 - f1[1])];
        let grip = [f64::from(moved_rect.x + 30.), f64::from(moved_rect.y + 11.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":grip}));
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        native.call(json!({"op":"post_mouse","kind":"drag","point":[grip[0] + 20., grip[1] + 20.]}));
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        native.call(json!({"op":"post_mouse","kind":"drag","point":local_row}));
        tick(cx, 150).await;
        draw(window, None, cx)?;
        draw(second, None, cx)?;
        let over_row = window.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].clone())?;
        let row_seen = second.update(cx, |c, _, _| c.sidebar_json())?;
        let row_outlined = row_seen["rows"].as_array().and_then(|r| r.iter().find(|r| r["id"] == held.as_str())).map(|r| r["pane_over"].clone()).unwrap_or_default();
        ensure!(over_row["away"] == format!("the end of space {held}") && over_row["hold"] == json!([id2, held]) && over_row["measured"].as_array().map(Vec::len) == Some(2)
            && over_row["hint"].as_str().is_some_and(|h| h.starts_with(&format!("Move “{label}” to the end of “"))) && row_outlined == true,
            "the pane drag from window 1 did not aim at window 2's row for {held} at {on_row:?}: {over_row}; window 2's row outlined {row_outlined}; window 1 logged {:?}", pane_lines(window, cx)?);
        let mut chip_pane = Value::Null;
        for _ in 0..20 {
            chip_pane = floats(cx)["chip"].clone();
            if chip_pane["shown"] == true && chip_pane["text"] == label.as_str() {
                break;
            }
            tick(cx, 100).await;
        }
        ensure!(chip_pane["shown"] == true && chip_pane["text"] == label.as_str(), "no chip window names {label} over window 2's row: {chip_pane}");
        // Held over the row, window 2 shows that space after HOLD_SECONDS.
        let held_from = std::time::Instant::now();
        ensure!(shown(second, cx)?.1.as_deref() != Some(held.as_str()), "window 2 showed {held} before the hold ran its time");
        let mut held_after = None;
        for _ in 0..40 {
            tick(cx, 50).await;
            draw(window, None, cx)?;
            draw(second, None, cx)?;
            if second.update(cx, |c, _, _| c.space_id() == Some(held.as_str()))? {
                held_after = Some(held_from.elapsed().as_millis());
                break;
            }
        }
        let switched = window.update(cx, |c, _, _| c.sidebar_json()["pane_drag"]["switched"].clone())?;
        ensure!(held_after.is_some_and(|ms| ms >= 250) && switched == json!([[id2, shown2]]), "holding over window 2's row did not show {held} there: it shows {:?}, switched {switched}; window 1 logged {:?}", shown(second, cx)?, pane_lines(window, cx)?);
        // Then onto the left side of a pane of that space in window 2's grid.
        let (target, target_rect) = second.update(cx, |c, _, _| grid_of(c).into_iter().find(|(id, _)| *id != moved))?.ok_or_else(|| anyhow::anyhow!("window 2 shows no pane of {held}"))?;
        let target_empty = second.update(cx, |c, _, _| c.layout_lists().1.iter().flat_map(|s| s.shown()).any(|l| l.id == target && l.kind == "empty"))?;
        let on_grid = (f2[0] + target_rect.x + 8., f2[1] + target_rect.y + target_rect.h / 2.);
        let local_grid = [f64::from(on_grid.0 - f1[0]), f64::from(on_grid.1 - f1[1])];
        native.call(json!({"op":"post_mouse","kind":"drag","point":local_grid}));
        tick(cx, 150).await;
        draw(window, None, cx)?;
        draw(second, Some(output.join("client-pane-away-grid.png")), cx)?;
        let over_grid = window.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].clone())?;
        let lit = second.update(cx, |c, _, _| c.grid_drop_highlight())?;
        let lit_expect = wheel_gpui::grid_drop::highlight(wheel_gpui::grid_drop::Zone::Edge(wheel_proto::Dir::Left), target_rect);
        ensure!(over_grid["away"] == format!("{target} left in space {held}") && over_grid["hint"].as_str().is_some_and(|h| h.starts_with(&format!("Dock “{label}” on the left of {target}"))) && lit == Some(lit_expect),
            "the pane drag did not aim at the left of {target} in window 2 at {on_grid:?}: {over_grid}; window 2 lights {lit:?}, not {lit_expect:?}");
        native.call(json!({"op":"post_mouse","kind":"up","point":local_grid}));
        let mut docked = false;
        for _ in 0..50 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            draw(window, None, cx)?;
            draw(second, None, cx)?;
            if second.update(cx, |c, _, _| c.space_id() == Some(held.as_str()) && holding(c, &moved).as_deref() == Some(held.as_str()) && grid_of(c).iter().any(|(id, _)| *id == moved))?
                && window.update(cx, |c, _, _| holding(c, &moved).as_deref() == Some(held.as_str()))?
            {
                docked = true;
                break;
            }
        }
        let docked_grid = second.update(cx, |c, _, _| grid_of(c))?;
        // A target space whose only pane is empty loses it to the pane that arrives (wheeld's pane_move).
        let left_of = if target_empty {
            docked_grid.len() == 1 && docked_grid[0].0 == moved
        } else {
            docked_grid.iter().find(|(id, _)| *id == moved).zip(docked_grid.iter().find(|(id, _)| *id == target)).is_some_and(|(m, t)| m.1.x < t.1.x)
        };
        ensure!(docked && left_of && window.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].is_null())? && floats(cx)["chip"]["shown"] == false,
            "the drop left {moved} in {:?}, window 2 showing {:?} with {docked_grid:?}; window 1 logged {:?}", window.update(cx, |c, _, _| holding(c, &moved))?, shown(second, cx)?, pane_lines(window, cx)?);
        draw(second, Some(output.join("client-pane-away-docked.png")), cx)?;
        // From window 2 onto the desktop: the pane moves into a new space in a little window, grown
        // from a card centred on the drop.
        let moved_rect2 = docked_grid.iter().find(|(id, _)| *id == moved).map(|m| m.1).unwrap();
        let grip2 = [f64::from(moved_rect2.x + 30.), f64::from(moved_rect2.y + 11.)];
        let desk_pane = (f1[0] + f1[2] + 100., f2[1] + 300.);
        let local_desk = [f64::from(desk_pane.0 - f2[0]), f64::from(desk_pane.1 - f2[1])];
        native2.call(json!({"op":"post_mouse","kind":"down","point":grip2}));
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        native2.call(json!({"op":"post_mouse","kind":"drag","point":[grip2[0] + 20., grip2[1] + 20.]}));
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(second, None, cx)?;
        native2.call(json!({"op":"post_mouse","kind":"drag","point":local_desk}));
        tick(cx, 150).await;
        draw(second, None, cx)?;
        let over_desk_pane = second.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].clone())?;
        let desk_chip_text = format!("{label} → new little window");
        let mut desk_chip = Value::Null;
        for _ in 0..20 {
            desk_chip = floats(cx)["chip"].clone();
            if desk_chip["text"] == desk_chip_text.as_str() {
                break;
            }
            tick(cx, 100).await;
        }
        ensure!(over_desk_pane["away"] == "the desktop" && over_desk_pane["hint"] == format!("Release to move “{label}” into a new space in a little window") && desk_chip["shown"] == true && desk_chip["text"] == desk_chip_text.as_str(),
            "the pane drag from window 2 did not aim at the desktop at {desk_pane:?}: {over_desk_pane}; chip {desk_chip}");
        native2.call(json!({"op":"post_mouse","kind":"up","point":local_desk}));
        let mut pane_little = None;
        for _ in 0..50 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            draw(second, None, cx)?;
            let new_space = second.update(cx, |c, _, _| holding(c, &moved))?.filter(|s| *s != held);
            pane_little = new_space.clone().and_then(|s| cx.update(|_| wheel_gpui::windows::with(|r| r.little_showing(wheel_gpui::daemon::LOCAL, &s).map(|l| (s.clone(), l.id.clone(), l.owner.clone())))));
            if pane_little.is_some() {
                break;
            }
        }
        let (pane_space, pane_little_id, pane_little_owner) = pane_little.ok_or_else(|| anyhow::anyhow!("the pane's drop on the desktop opened no little window: {moved} is in {:?}; window 2 logged {:?}", second.update(cx, |c, _, _| holding(c, &moved)).ok(), pane_lines(second, cx).ok()))?;
        let pane_little_handle = cx.update(|_| wheel_gpui::window_handle(&pane_little_id)).ok_or_else(|| anyhow::anyhow!("no handle for little window {pane_little_id}"))?;
        let pane_little_native = pane_little_handle.update(cx, |c, _, _| c.native())?;
        let pane_little_expect = (desk_pane.0 - 240., desk_pane.1 - 165.);
        let mut pane_little_frame = vec![];
        for _ in 0..20 {
            draw(pane_little_handle, None, cx)?;
            tick(cx, 100).await;
            pane_little_frame = frame_of(&pane_little_native);
            if pane_little_frame.len() == 4 && (pane_little_frame[0] - pane_little_expect.0).abs() < 2. && (pane_little_frame[1] - pane_little_expect.1).abs() < 2. {
                break;
            }
        }
        ensure!(pane_little_frame.len() == 4 && (pane_little_frame[0] - pane_little_expect.0).abs() < 2. && (pane_little_frame[1] - pane_little_expect.1).abs() < 2. && floats(cx)["chip"]["shown"] == false,
            "the little window for {pane_space} is at {pane_little_frame:?}; expected its top left at {pane_little_expect:?}");
        draw(pane_little_handle, Some(output.join("client-pane-away-little.png")), cx)?;
        pane_little_handle.update(cx, |c, _, _| c.little_back())?;
        for _ in 0..30 {
            draw(pane_little_handle, None, cx).ok();
            tick(cx, 100).await;
            if cx.update(|_| wheel_gpui::window_handle(&pane_little_id)).is_none() {
                break;
            }
        }
        ensure!(cx.update(|_| wheel_gpui::window_handle(&pane_little_id)).is_none(), "the little window {pane_little_id} did not close");
        // From window 2, which shows the new space, onto the room under window 1's rows: the pane
        // moves into a new space in window 1's session.
        let mut moved_rect3 = None;
        for _ in 0..30 {
            second.update(cx, |c, _, cx| {
                c.select_space(&pane_space);
                cx.notify();
            })?;
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            draw(second, None, cx)?;
            moved_rect3 = second.update(cx, |c, _, _| (c.space_id() == Some(pane_space.as_str())).then(|| grid_of(c).into_iter().find(|(id, _)| *id == moved).map(|m| m.1)).flatten())?;
            if moved_rect3.is_some() {
                break;
            }
        }
        let moved_rect3 = moved_rect3.ok_or_else(|| anyhow::anyhow!("window 2 never showed {pane_space} holding {moved}: it shows {:?}", shown(second, cx).ok()))?;
        let grip3 = [f64::from(moved_rect3.x + 30.), f64::from(moved_rect3.y + 11.)];
        let bar1 = window.update(cx, |c, _, _| c.sidebar_rect())?;
        // The room is the list's empty space under its last heading or row; the bottom row under it is on no space.
        let listed = window.update(cx, |c, _, _| c.sidebar_json())?;
        let list_end = ["rows", "hosts", "sessions", "away", "new_sessions"].iter()
            .flat_map(|k| listed[*k].as_array().cloned().unwrap_or_default())
            .filter_map(|e| e["frame"].as_array().map(|f| f[1].as_f64().unwrap_or(0.) + f[3].as_f64().unwrap_or(0.)))
            .fold(0f64, f64::max) as f32;
        let on_room = (f1[0] + bar1.x + 30., f1[1] + list_end + 20.);
        let local_room = [f64::from(on_room.0 - f2[0]), f64::from(on_room.1 - f2[1])];
        native2.call(json!({"op":"post_mouse","kind":"down","point":grip3}));
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        native2.call(json!({"op":"post_mouse","kind":"drag","point":[grip3[0] + 20., grip3[1] + 20.]}));
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(second, None, cx)?;
        native2.call(json!({"op":"post_mouse","kind":"drag","point":local_room}));
        tick(cx, 150).await;
        draw(second, None, cx)?;
        draw(window, Some(output.join("client-pane-away-room.png")), cx)?;
        let over_room = second.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].clone())?;
        let room_outlined = window.update(cx, |c, _, _| c.sidebar_json()["pane_new_space"].clone())?;
        ensure!(over_room["away"] == format!("a new space in window {id1}") && over_room["hint"].as_str().is_some_and(|h| h.starts_with(&format!("Move “{label}” into a new space in “"))) && room_outlined == true,
            "the pane drag from window 2 did not aim at window 1's sidebar room at {on_room:?}: {over_room}; window 1 outlines it {room_outlined}");
        native2.call(json!({"op":"post_mouse","kind":"up","point":local_room}));
        let mut room_space = None;
        for _ in 0..50 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            draw(second, None, cx)?;
            draw(window, None, cx)?;
            room_space = window.update(cx, |c, _, _| holding(c, &moved).filter(|s| *s != pane_space && c.session_spaces().iter().any(|x| x.id == *s)))?;
            if room_space.is_some() && second.update(cx, |c, _, _| holding(c, &moved) == room_space)? {
                break;
            }
        }
        let room_space = room_space.ok_or_else(|| anyhow::anyhow!("the drop on window 1's sidebar room left {moved} in {:?}; window 2 logged {:?}", window.update(cx, |c, _, _| holding(c, &moved)).ok(), pane_lines(second, cx).ok()))?;
        let pane_away = json!({
            "pane": moved, "label": label,
            "onto_row": {"away": over_row["away"], "hint": over_row["hint"], "hold": over_row["hold"], "row_outlined": row_outlined, "chip": chip_pane["text"], "held_ms": held_after, "switched": switched},
            "onto_grid": {"away": over_grid["away"], "hint": over_grid["hint"], "lit": lit.map(|r| [r.x, r.y, r.w, r.h]), "pane_left_of_target": left_of, "target_was_empty": target_empty},
            "onto_desktop": {"away": over_desk_pane["away"], "chip": desk_chip["text"], "space": pane_space, "little": pane_little_id, "owner": pane_little_owner, "frame": pane_little_frame},
            "onto_room": {"away": over_room["away"], "hint": over_room["hint"], "outlined": room_outlined, "space": room_space},
        });
        for space in [&room_space, &pane_space, &away_space] {
            // A space its last pane left may be gone already.
            if !window.update(cx, |c, _, _| c.layout_lists().1.iter().any(|x| x.id == **space))? {
                continue;
            }
            let (ok, _, err) = run_pumped(&["space", "close", space], &mut connection, &mut layouts, window, cx).await?;
            ensure!(ok, "wheel space close {space} after the pane drags failed: {err}");
        }
        let _ = std::fs::remove_dir_all(&pane_dir);
        pane_away
    };
    let (ok, _, err) = run_pumped(&["space", "close", &dragged], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space close for the dragged space failed: {err}");
    let _ = std::fs::remove_dir_all(&drag_dir);
    let first_side = Side { h: window, native: native.clone(), f: f1.clone(), id: id1.clone() };
    let second_side = Side { h: second, native: native2.clone(), f: f2.clone(), id: id2.clone() };
    if let Some(space) = first_space.clone() {
        window.update(cx, |c, _, cx| {
            c.select_space(&space);
            cx.notify();
        })?;
    }
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    // The last case closes the second window mid-drag; its connection ends: wheeld forgets its
    // view, the first stays.
    pane_away["more"] = pane_drag_cases(&first_side, &second_side, &mut connection, &mut layouts, cx).await?;
    let mut gone = false;
    for _ in 0..60 {
        if reported_views()?.iter().all(|w| w.0 != id2) {
            gone = true;
            break;
        }
        tick(cx, 100).await;
    }
    ensure!(gone, "wheeld still lists the closed window {id2}: {:?}", reported_views()?);
    ensure!(reported_views()?.iter().any(|w| w.0 == id1), "closing the second window dropped the first's view");
    ensure!(native.status()["panes"].as_object().is_some_and(|p| native_panes.iter().all(|(id, _)| p.contains_key(id))), "the first window lost its views");
    // The drags needed the sidebar; the sections after these read the title row, which the sidebar empties.
    window.update(cx, |c, _, _| c.set_sidebar(false))?;
    draw(window, None, cx)?;
    Ok((Run { connection, layouts, window, native, markers, output }, pane_away))
}

/// `wheel window` and the window menus: rename, new, move, close and Rename Session….
async fn window_commands(run: Run, first_session: Option<String>, id1: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // `wheel window` and the window menus (wheel-ynjo.7.2; AppModel+Windows.swift): the app's
    // server directory offers to run window commands, and answers each from the app's list of
    // windows, acting on them through their handles.
    let window_ls = |out: &str| -> Result<Value> { serde_json::from_str(out).map_err(|e| anyhow::anyhow!("wheel window ls --json printed {out:?}: {e}")) };
    let (ok, out, err) = run_pumped(&["window", "ls", "--json"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel window ls failed: {err}");
    let listed = window_ls(&out)?;
    let first_space_name = window.update(cx, |c, _, _| c.space_id().and_then(|s| c.space_name(s)))?;
    ensure!(listed["windows"].as_array().map(Vec::len) == Some(1) && listed["windows"][0]["id"] == json!(id1), "wheel window ls lists {listed}");
    ensure!(listed["windows"][0]["title"] == json!(first_space_name) && listed["windows"][0]["session"] == json!(first_session) && listed["windows"][0]["focused"] == true, "the window reads {}", listed["windows"][0]);
    ensure!(listed["background"].as_array().is_some_and(|b| !b.is_empty()), "the second session's spaces are not the background: {listed}");
    // Rename by id, then by the new name; an empty name clears it.
    let (ok, _, err) = run_pumped(&["window", "rename", &id1, "Notes"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && window.update(cx, |c, _, _| c.win.window_name.clone())?.as_deref() == Some("Notes"), "wheel window rename left the name {:?}: {err}", window.update(cx, |c, _, _| c.win.window_name.clone())?);
    let (_, out, _) = run_pumped(&["window", "ls"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(out.contains(&format!("{id1}  Notes  ")), "wheel window ls prints {out:?}");
    let (ok, _, err) = run_pumped(&["window", "rename", "Notes", ""], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && window.update(cx, |c, _, _| c.win.window_name.is_none())?, "an empty name kept the name: {err}");
    let (ok, _, err) = run_pumped(&["window", "rename", "Nowhere", "x"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(!ok && err.contains("no window Nowhere; the windows are"), "renaming a window that is not there said {err:?}");
    // A new window, named, on the session the focused window shows.
    let before_new = cx.update(|app| app.windows().into_iter().filter_map(|window| ClientWindow::from_any(window, app)).count());
    let (ok, out, err) = run_pumped(&["window", "new", "--name", "Second"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel window new failed: {err}");
    let new_id = out.trim().to_owned();
    let made = cx.update(|_| wheel_gpui::window_handle(&new_id)).ok_or_else(|| anyhow::anyhow!("wheel window new printed {new_id:?}, which is no window"))?;
    ensure!(cx.update(|app| app.windows().into_iter().filter_map(|window| ClientWindow::from_any(window, app)).count()) == before_new + 1, "wheel window new opened no window");
    for _ in 0..30 {
        if made.update(cx, |c, _, _| c.session_id().is_some())? {
            break;
        }
        tick(cx, 100).await;
    }
    ensure!(made.update(cx, |c, _, _| (c.win.window_name.clone(), c.session_id().map(str::to_owned)))? == (Some("Second".into()), first_session.clone()), "the new window is {:?}", made.update(cx, |c, _, _| (c.win.window_name.clone(), c.session_id().map(str::to_owned)))?);
    // `wheel space move` puts a new space in the named window's session and shows it there.
    let dir = std::env::temp_dir().join(format!("wheel-gpui-window-move-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let (ok, out, err) = run_pumped(&["space", "new", "--dir", &dir.to_string_lossy(), "--name", "moved"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space new failed: {err}");
    let moved = out.trim().to_owned();
    // wheeld forwards the move to one of the windows, which resolves the name against the spaces it holds: wait until each has the new one's broadcast.
    let mut known = false;
    for _ in 0..300 {
        if window.update(cx, |c, _, _| c.space_name(&moved).is_some())? && made.update(cx, |c, _, _| c.space_name(&moved).is_some())? {
            known = true;
            break;
        }
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
    }
    let lists = |w: ClientWindow, cx: &mut AsyncApp| w.update(cx, |c, _, _| c.session_spaces().iter().map(|s| s.id.clone()).collect::<Vec<_>>());
    ensure!(known, "the new space {moved} never reached both windows' lists: the first window's session shows {:?}, the new window's {:?}", lists(window, cx)?, lists(made, cx)?);
    let (ok, out, err) = run_pumped(&["space", "move", "moved", "Second"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space move failed: {err} {out}");
    let mut placed = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if made.update(cx, |c, _, _| c.space_id() == Some(moved.as_str()))? {
            placed = true;
            break;
        }
    }
    ensure!(placed, "the moved space never showed in the window: {:?}", shown(made, cx)?);
    ensure!(window.update(cx, |c, _, _| c.session_spaces().iter().any(|s| s.id == moved))?, "the moved space is not in the session the window shows");
    let (ok, _, err) = run_pumped(&["space", "move", "moved", "background"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(!ok && err.contains("a space is always in a session"), "moving to the background said {err:?}");
    let (ok, _, err) = run_pumped(&["space", "close", &moved], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space close failed: {err}");
    let _ = std::fs::remove_dir_all(&dir);
    // Two windows show the session: closing one asks nothing.
    let (ok, _, err) = run_pumped(&["window", "close", "Second"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel window close failed: {err}");
    for _ in 0..20 {
        if cx.update(|_| wheel_gpui::window_handle(&new_id)).is_none() {
            break;
        }
        tick(cx, 100).await;
    }
    ensure!(cx.update(|_| wheel_gpui::window_handle(&new_id)).is_none(), "the second window on a shared session stayed open");
    // The last window on a session that holds spaces closes at once, by `wheel window close` and
    // by Close Window and by the red light: its session runs on in the background, and a new
    // window shows it again.
    let (ok, out, err) = run_pumped(&["window", "ls", "--json"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel window ls failed: {err}");
    let listed_now = window_ls(&out)?;
    let background_space = listed_now["background"][0]["id"].as_str().map(str::to_owned).ok_or_else(|| anyhow::anyhow!("no background space to open a window on: {listed_now}"))?;
    let mut closed_last = vec![];
    for how in ["wheel window close", "Close Window", "the red light"] {
        let (ok, out, err) = run_pumped(&["window", "new", "--name", "Last", "--space", &background_space], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "wheel window new --space {background_space} failed: {err}");
        let last_id = out.trim().to_owned();
        let last = cx.update(|_| wheel_gpui::window_handle(&last_id)).ok_or_else(|| anyhow::anyhow!("wheel window new printed {last_id:?}, which is no window"))?;
        let mut session = None;
        for _ in 0..30 {
            session = last.update(cx, |c, _, _| (c.space_id() == Some(background_space.as_str())).then(|| c.session_id().map(str::to_owned)).flatten())?;
            if session.is_some() {
                break;
            }
            tick(cx, 100).await;
        }
        let session = session.ok_or_else(|| anyhow::anyhow!("the window opened on {background_space} never showed it"))?;
        ensure!(wheel_gpui::windows::with(|r| r.windows.iter().filter(|w| w.session.as_deref() == Some(session.as_str())).count()) == 1, "another window shows session {session}");
        if how == "Close Window" {
            last.update(cx, |c, _, cx| c.run_action("close-window", cx))?;
            // A hidden window renders only when drawn, and its render is what removes it.
            draw(last, None, cx)?;
        } else if how == "the red light" {
            let closes = gpui::AnyWindowHandle::from(last).update(cx, |_, window, cx| {
                let now = wheel_gpui::red_light(window, cx);
                if now {
                    window.remove_window();
                }
                now
            })?;
            ensure!(closes, "the red light on the last window of session {session} kept it open");
        } else {
            let (ok, _, err) = run_pumped(&["window", "close", &last_id], &mut connection, &mut layouts, window, cx).await?;
            ensure!(ok, "wheel window close on the last window of session {session} failed: {err}");
        }
        for _ in 0..20 {
            if cx.update(|_| wheel_gpui::window_handle(&last_id)).is_none() {
                break;
            }
            tick(cx, 100).await;
        }
        ensure!(cx.update(|_| wheel_gpui::window_handle(&last_id)).is_none(), "{how} left the last window of session {session} open");
        pump(&mut connection, 300, &mut layouts, window, cx).await?;
        let (ok, out, err) = run_pumped(&["window", "ls", "--json"], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "wheel window ls failed: {err}");
        let after = window_ls(&out)?;
        let running = window.update(cx, |c, _, _| c.layout_lists().0.iter().any(|s| s.id == session && s.spaces.contains(&background_space)))?;
        ensure!(running && after["background"].as_array().is_some_and(|b| b.iter().any(|s| s["id"] == json!(background_space))),
            "after {how} closed the last window, session {session} is listed {running} and the background reads {}", after["background"]);
        closed_last.push(json!({"how": how, "window": last_id, "session": session, "running": running, "background": after["background"]}));
    }
    // Rename Window… from the palette's action: the title row shows the field, in the session pill in Spaces mode.
    window.update(cx, |c, _, cx| c.run_action("rename-window", cx))?;
    press(window, &["shift-d", "e", "s", "k"].map(chord), cx)?;
    ensure!(window.update(cx, |c, _, _| c.renaming_window() && c.header_chips().iter().any(|chip| chip.hit == Hit::Title || chip.hit == Hit::Host))?, "Rename Window shows no field in the title row");
    draw(window, Some(output.join("client-window-rename.png")), cx)?;
    let enter = wheel_gpui::keymap::KeyChord::parse("enter").unwrap().keystroke();
    window.update(cx, |c, _, cx| c.key(&gpui::KeyDownEvent { keystroke: enter.clone(), is_held: false, prefer_character_input: false }, cx))?;
    ensure!(window.update(cx, |c, _, _| (c.win.window_name.clone(), c.window_title()))? == (Some("Desk".into()), "Desk".into()), "Rename Window named it {:?}", window.update(cx, |c, _, _| c.win.window_name.clone())?);
    draw(window, Some(output.join("client-window-named.png")), cx)?;
    window.update(cx, |c, _, _| c.set_window_name(None))?;
    // Rename Session…: a card with the name in a field; Return sends it.
    let old_session_name = window.update(cx, |c, _, _| c.layout_lists().0.into_iter().find(|s| Some(s.id.as_str()) == c.session_id()).map(|s| s.name))?.unwrap_or_default();
    window.update(cx, |c, _, _| {
        if let Some(session) = c.session_id().map(str::to_owned) {
            c.begin_session_rename(&session);
        }
    })?;
    ensure!(window.update(cx, |c, _, _| c.name_edit.as_ref().map(|e| e.draft.clone()))? == Some(old_session_name.clone()), "Rename Session… opened no field holding {old_session_name:?}");
    window.update(cx, |c, _, _| { if let Some(e) = c.name_edit.as_mut() { e.draft = "Renamed".into(); } })?;
    draw(window, Some(output.join("client-session-rename.png")), cx)?;
    window.update(cx, |c, _, cx| c.key(&gpui::KeyDownEvent { keystroke: enter.clone(), is_held: false, prefer_character_input: false }, cx))?;
    let mut renamed = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.layout_lists().0.iter().any(|s| Some(s.id.as_str()) == c.session_id() && s.name == "Renamed"))? {
            renamed = true;
            break;
        }
    }
    ensure!(renamed, "the session was never renamed");
    let back = first_session.clone().unwrap_or_default();
    connection.send.send(wheel_gpui::daemon::frame(&ClientMsg::SessionRename { req: None, session: back, name: old_session_name.clone() }))?;
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let windows_report = json!({"ls": listed, "new": new_id, "moved": moved, "closed_last": closed_last, "session_renamed_from": old_session_name});
    Ok((Run { connection, layouts, window, native, markers, output }, windows_report))
}

/// Little windows: open, the short agent pane, back, the red light and Bring Back.
async fn little_windows(run: Run, id1: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let window_ls = |out: &str| -> Result<Value> { serde_json::from_str(out).map_err(|e| anyhow::anyhow!("wheel window ls --json printed {out:?}: {e}")) };
    // Little windows (wheel-ynjo.7.5.1; LittleWindow.swift, AppModel+Windows.swift): the space
    // menu's Open in Little Window opens the shown space in a window of its own, owned by this one,
    // whose tab and row dim and whose grid shows the placeholder; the strip's back icon, the red
    // light and Bring Back each close it, and the space's grid comes home.
    let little_space = window.update(cx, |c, _, _| c.space_id().map(str::to_owned))?.ok_or_else(|| anyhow::anyhow!("the window shows no space to open in a little window"))?;
    let home_panes = window.update(cx, |c, _, _| c.native_panes.clone())?;
    let menu_title = |cx: &mut AsyncApp| -> Result<Option<String>> {
        Ok(window.update(cx, |c, _, _| c.space_menu_items(&little_space).into_iter().find(|i| i.id == "little").map(|i| i.title))?)
    };
    ensure!(menu_title(cx)?.as_deref() == Some("Open in Little Window"), "the space menu offers {:?}", menu_title(cx)?);
    let open_little = |cx: &mut AsyncApp| -> Result<ClientWindow> {
        window.update(cx, |c, _, cx| {
            c.run_space_menu("little", &little_space, cx);
            cx.notify();
        })?;
        let id = window.update(cx, |c, _, _| c.little_showing(&little_space))?.ok_or_else(|| anyhow::anyhow!("Open in Little Window opened none: {}", window.update(cx, |c, _, _| c.little_json()).unwrap_or_default()))?;
        cx.update(|_| wheel_gpui::window_handle(&id)).ok_or_else(|| anyhow::anyhow!("little window {id} has no handle"))
    };
    let little = open_little(cx)?;
    let little_id = little.update(cx, |c, _, _| c.window_id().to_owned())?;
    let mut little_up = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if little.update(cx, |c, _, _| c.session_id().is_some() && c.space_id() == Some(little_space.as_str()))? {
            draw(little, None, cx)?;
            if little.update(cx, |c, _, _| home_panes.iter().all(|p| c.native_panes.contains(p)))? {
                little_up = true;
                break;
            }
        }
    }
    ensure!(little_up, "the little window never showed the space's panes: {:?} of {home_panes:?}", little.update(cx, |c, _, _| (c.space_id().map(str::to_owned), c.native_panes.clone()))?);
    draw(window, None, cx)?;
    let state = window.update(cx, |c, _, _| c.little_json())?;
    ensure!(state["space_away"] == true && window.update(cx, |c, _, _| c.scene().0.is_empty() && c.native_panes.is_empty())?, "the owner still draws the space away in its little window: {state}");
    ensure!(state["littles"] == json!([{"id": little_id, "space": little_space, "owner": id1, "pinned": false}]), "the app's list of little windows reads {}", state["littles"]);
    ensure!(little.update(cx, |c, _, _| c.little_json())?["mode"] == json!({"owner": id1, "space": little_space}), "the little window does not know its owner");
    ensure!(menu_title(cx)?.as_deref() == Some("Go to Little Window"), "with the little window open the menu offers {:?}", menu_title(cx)?);
    let (ok, out, err) = run_pumped(&["window", "ls", "--json"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel window ls failed: {err}");
    let little_ls = window_ls(&out)?;
    ensure!(little_ls["little"][0]["id"] == json!(little_id) && little_ls["little"][0]["space"]["id"] == json!(little_space) && little_ls["little"][0]["owner"] == json!(id1), "wheel window ls lists the little windows as {}", little_ls["little"]);
    ensure!(little_ls["windows"].as_array().is_some_and(|w| w.iter().all(|w| w["id"] != json!(little_id))), "a little window is listed as a main window: {little_ls}");
    // The Dock icon while a little window is the only one on screen (wheel-h9an): GPUI's delegate
    // hands every click to the reopen callback, and a little window counts as no main window. A
    // headless app sets no delegate for AppKit to click, so the check runs the callback itself;
    // its windows are never shown, so no main window is visible.
    app_menu_bar(cx)?;
    ensure!(cx.update(|_| wheel_gpui::appkit::reopen::installed()), "GPUI's delegate still answers the Dock icon with its own method");
    let before: Vec<String> = cx.update(|_| wheel_gpui::window_handles().into_iter().map(|(id, _)| id).collect());
    cx.update(wheel_gpui::view::reopen);
    let mut docked = None;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        docked = cx.update(|_| wheel_gpui::window_handles().into_iter().find(|(id, _)| !before.contains(id)));
        if docked.is_some() {
            break;
        }
    }
    let (docked_id, docked) = docked.ok_or_else(|| anyhow::anyhow!("the Dock icon with a little window visible opened no window"))?;
    ensure!(!docked.update(cx, |c, _, _| c.is_little())?, "the Dock icon opened little window {docked_id}");
    docked.update(cx, |c, _, cx| c.run_action("close-window", cx))?;
    for _ in 0..30 {
        draw(docked, None, cx).ok();
        if cx.update(|_| wheel_gpui::window_handle(&docked_id)).is_none() {
            break;
        }
        tick(cx, 100).await;
    }
    ensure!(cx.update(|_| wheel_gpui::window_handle(&docked_id)).is_none(), "the window the Dock icon opened, {docked_id}, did not close");
    draw(window, Some(output.join("client-little-placeholder.png")), cx)?;
    draw(little, Some(output.join("client-little-window.png")), cx)?;
    // The little window's agent pane is shorter than its label, composer and footer: nothing it
    // draws lands below its frame, where the window's bottom inset shows one flat colour.
    let short_pane = little.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| p.leaf.kind == "agent"))?.ok_or_else(|| anyhow::anyhow!("the little window shows no agent pane"))?;
    let short_rect = short_pane.rect;
    let little_any: gpui::AnyWindowHandle = little.into();
    let (short_height, short_from, short_colours, short_inside) = little_any.update(cx, |_, w, cx| -> Result<(u32, u32, std::collections::BTreeSet<u32>, usize)> {
        w.draw(cx).clear();
        let image = w.render_to_image()?;
        let scale = image.width() as f32 / f32::from(w.viewport_size().width);
        let (x0, x1) = (((short_rect.x + 4.) * scale) as u32, ((short_rect.x + short_rect.w - 4.) * scale) as u32);
        let y0 = ((short_rect.y + short_rect.h) * scale).ceil() as u32 + 1;
        let mut colours = std::collections::BTreeSet::new();
        for y in y0..image.height() {
            for x in x0..x1.min(image.width()) {
                let [r, g, b, _] = image.get_pixel(x, y).0;
                colours.insert(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b));
            }
        }
        // The body under the title still draws its label and composer.
        let mut inside = std::collections::BTreeSet::new();
        for y in ((short_rect.y + TITLE) * scale) as u32..((short_rect.y + short_rect.h) * scale) as u32 {
            for x in x0..x1.min(image.width()) {
                inside.insert(image.get_pixel(x, y).0);
            }
        }
        Ok((image.height(), y0, colours, inside.len()))
    })??;
    ensure!(short_rect.h < 140. && short_from < short_height, "the little window's agent pane is not short, or reaches the window's bottom: {short_rect:?}, window {short_height} px, strip from {short_from}");
    ensure!(short_colours.len() == 1, "the little window's agent pane ({short_rect:?}) draws below its frame: {} colours under it, {:x?}", short_colours.len(), short_colours.iter().take(8).collect::<Vec<_>>());
    ensure!(short_inside > 1, "the little window's agent pane ({short_rect:?}) draws nothing in its body: {short_inside} colour");
    let little_short = json!({"pane": [short_rect.x, short_rect.y, short_rect.w, short_rect.h], "rows_below": short_height - short_from, "colours_below": short_colours.len(), "colours_inside": short_inside});
    // Go to Little Window from the menu again opens no second one.
    window.update(cx, |c, _, cx| c.run_space_menu("little", &little_space, cx))?;
    ensure!(window.update(cx, |c, _, _| c.little_json())?["littles"].as_array().map(Vec::len) == Some(1), "Go to Little Window opened a second little window");
    let wait_closed = async |id: &str, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp| -> Result<bool> {
        for _ in 0..40 {
            pump(connection, 100, layouts, window, cx).await?;
            // A hidden window renders only when drawn, and its render is what removes it.
            if let Some(open) = cx.update(|_| wheel_gpui::window_handle(id)) {
                let _ = draw(open, None, cx);
            }
            if cx.update(|_| wheel_gpui::window_handle(id)).is_none() {
                draw(window, None, cx)?;
                return Ok(window.update(cx, |c, _, _| !c.space_away() && c.little_showing(&little_space).is_none())?);
            }
        }
        Ok(false)
    };
    // The strip's back icon.
    little.update(cx, |c, _, cx| {
        c.little_back();
        cx.notify();
    })?;
    ensure!(wait_closed(&little_id, &mut connection, &mut layouts, cx).await?, "the back icon left the little window open or the owner's grid away");
    ensure!(window.update(cx, |c, _, _| home_panes.iter().all(|p| c.native_panes.contains(p)))?, "the owner did not take its space's panes back: {:?}", window.update(cx, |c, _, _| c.native_panes.clone())?);
    draw(window, Some(output.join("client-little-back.png")), cx)?;
    // The red light: the window may close at once, and the space comes home.
    let little = open_little(cx)?;
    let red_id = little.update(cx, |c, _, _| c.window_id().to_owned())?;
    let closes = gpui::AnyWindowHandle::from(little).update(cx, |_, window, cx| {
        let now = wheel_gpui::red_light(window, cx);
        if now {
            window.remove_window();
        }
        now
    })?;
    ensure!(closes, "a little window's red light asked a question");
    ensure!(wait_closed(&red_id, &mut connection, &mut layouts, cx).await?, "the red light left the owner's grid away");
    // Bring Back from the owner's placeholder.
    let little = open_little(cx)?;
    let brought_id = little.update(cx, |c, _, _| c.window_id().to_owned())?;
    window.update(cx, |c, _, cx| c.bring_back(&little_space, cx))?;
    ensure!(wait_closed(&brought_id, &mut connection, &mut layouts, cx).await?, "Bring Back left the little window open");
    let little_report = json!({"short_agent_pane": little_short, "space": little_space, "owner": id1, "panes": home_panes, "ls": little_ls["little"], "closed_by": ["back", "red light", "bring back"],
        "pictures": ["client-little-placeholder.png", "client-little-window.png", "client-little-back.png"]});
    Ok((Run { connection, layouts, window, native, markers, output }, little_report))
}

/// Empty pane `pane`'s picker as `/state` carries it.
fn picker_state(window: ClientWindow, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    Ok(window.update(cx, |c, _, _| c.picker_json(pane).unwrap_or(Value::Null))?)
}

fn picker_ids(state: &Value) -> Vec<String> {
    state["rows"].as_array().map(|r| r.iter().map(|x| x["id"].as_str().unwrap_or("").to_owned()).collect()).unwrap_or_default()
}

/// Check empty pane `pane`'s drawn picker: a column at most 560 x 640, centred in the pane's body
/// with at least a 13 pt margin, the folder bar as wide as the column. Returns the column's size.
fn picker_column(window: ClientWindow, pane: &str, cx: &mut AsyncApp) -> Result<(f64, f64)> {
    draw(window, None, cx)?;
    let state = picker_state(window, pane, cx)?;
    let rect = |key: &str| -> Result<[f64; 4]> { Ok(serde_json::from_value(state[key].clone())?) };
    let ([bx, by, bw, bh], [x, y, w, h], dir) = (rect("body")?, rect("column")?, rect("dir_rect")?);
    let close = |a: f64, b: f64| (a - b).abs() <= 1.;
    ensure!(close(w, (bw - 26.).min(560.)) && close(h, (bh - 26.).min(640.)), "the picker's column is {w} x {h} in a body {bw} x {bh}");
    ensure!(close(x - bx, (bw - w) / 2.) && close(y - by, (bh - h) / 2.), "the picker's column at {x},{y} is not centred in the body at {bx},{by} {bw} x {bh}");
    ensure!(close(dir[0], x) && close(dir[1], y) && close(dir[2], w), "the folder bar {dir:?} is not the top of the column at {x},{y} {w} wide");
    Ok((w, h))
}
/// Wait until empty pane `pane`'s picker lists the space's artifacts and has drawn its rects;
/// answers its state and the number of items it searches.
async fn picker_listed(pane: &str, connection: &mut Connection, layouts: &mut usize, window: ClientWindow, cx: &mut AsyncApp) -> Result<(Value, usize)> {
    let mut state = Value::Null;
    for _ in 0..100 {
        pump(connection, 100, layouts, window, cx).await?;
        draw(window, None, cx)?;
        state = picker_state(window, pane, cx)?;
        if picker_ids(&state).iter().any(|id| id.starts_with("artifact:")) && state["field"].is_array() {
            let total = state["total"].as_u64().unwrap_or(0) as usize;
            return Ok((state, total));
        }
    }
    anyhow::bail!("the picker of {pane} never listed the space's artifacts: {state}")
}

/// Web panes: artifacts under the `wheel-page` scheme, reloads, and the pane picker.
async fn web_panes(run: Run, webs: Vec<&String>, cli_path: String, before: Value, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // Web panes: an artifact's page opens under the client's own `wheel-page` scheme, fetched from
    // wheeld with the token in a header (never in the page's address), in a store of its own; the
    // page's script reached wheeld through `.wheel/client.js`; a file written into the folder
    // reloads the pane; and the pane picker of a new empty pane lists the space's artifacts,
    // ranks them as typed and opens the selected one on Return.
    let html_pane = webs.first().copied().ok_or_else(|| anyhow::anyhow!("no web pane"))?.clone();
    let address = before["panes"][html_pane.as_str()]["url"].as_str().unwrap_or("").to_owned();
    ensure!(address == format!("wheel-page://pages/artifacts/{html_pane}/"), "the HTML pane's address is {address:?}");
    let http_status = before["panes"][html_pane.as_str()]["status"].clone();
    ensure!(http_status == 200, "the HTML pane's document status is {http_status}");
    let store = before["panes"][html_pane.as_str()]["store"].as_str().unwrap_or("").to_owned();
    ensure!(store.len() == 36, "the HTML pane has no page store: {store:?}");
    let run = |args: &[&str]| -> Result<std::process::Output> {
        Ok(std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?)
    };
    let seen = run(&["artifact", "state", &html_pane, "seen", "--wait", "--timeout", "30"])?;
    let seen_text = String::from_utf8_lossy(&seen.stdout).to_string();
    ensure!(seen.status.success() && (seen_text.contains("\"ok\": true") || seen_text.contains("\"ok\":true")), "the page's wheel.set never reached wheeld: {seen_text}{}", String::from_utf8_lossy(&seen.stderr));
    let loads_before = before["panes"][html_pane.as_str()]["loads"].as_array().map(Vec::len).unwrap_or(0);
    let html_dir = PathBuf::from(std::env::var("WHEEL_CLIENT_HTML")?);
    let page_v2 = std::fs::read_to_string(html_dir.join("index.html"))?.replace("Fixture artifact", "Fixture artifact v2");
    std::fs::write(html_dir.join("index.html"), page_v2)?;
    // `pane_reload` arrives over the client's own connection, so the wait pumps it.
    let mut reloaded = native.status();
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        reloaded = native.status();
        let p = &reloaded["panes"][html_pane.as_str()];
        if p["reloads"].as_u64().unwrap_or(0) >= 1 && p["loads"].as_array().and_then(|a| a.last()).and_then(Value::as_str) == Some("Fixture artifact v2") {
            break;
        }
    }
    ensure!(reloaded["panes"][html_pane.as_str()]["reloads"].as_u64().unwrap_or(0) >= 1, "the HTML pane never reloaded after its file changed: {}", reloaded["panes"][html_pane.as_str()]);
    let reloads = reloaded["panes"][html_pane.as_str()]["reloads"].clone();
    let title_after = reloaded["panes"][html_pane.as_str()]["loads"].as_array().and_then(|a| a.last()).cloned().unwrap_or_default();
    let split_out = run(&["pane", "split", &html_pane, "right"])?;
    ensure!(split_out.status.success(), "pane split failed: {}", String::from_utf8_lossy(&split_out.stderr));
    let new_pane = String::from_utf8_lossy(&split_out.stdout).lines().last().unwrap_or_default().trim().to_owned();
    let mut new_rect = None;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        new_rect = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| p.leaf.id == new_pane && p.leaf.kind == "empty").map(|p| p.rect))?;
        if new_rect.is_some() {
            break;
        }
    }
    new_rect.ok_or_else(|| anyhow::anyhow!("the split pane {new_pane} never arrived as an empty pane"))?;
    // The grid balances on open and the panes animate there; the click goes where the new pane comes to rest.
    for _ in 0..30 {
        draw(window, None, cx)?;
        tick(cx, 50).await;
        if window.update(cx, |c, _, _| c.state_json()["grid_motion"]["moving"] != true)? {
            break;
        }
    }
    draw(window, None, cx)?;
    let new_rect = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| p.leaf.id == new_pane).map(|p| p.rect))?
        .ok_or_else(|| anyhow::anyhow!("the split pane {new_pane} left the grid"))?;
    let body = empty_body_point(new_rect);
    native.call(json!({"op":"post_mouse","kind":"down","point":body}));
    native.call(json!({"op":"post_mouse","kind":"up","point":body}));
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let focused = window.update(cx, |c, _, _| c.focus.current.clone())?;
    ensure!(focused.as_deref() == Some(new_pane.as_str()), "the click at {body:?} did not focus the empty pane {new_pane} at {new_rect:?}: focus is on {focused:?}, the click hit {}", native.call(json!({"op":"hit","point":body})));
    // The pane picker: the empty pane lists the space's plugin panes and artifacts, its field has
    // the keys from the start, and the button row and the field keep one rect in every state.
    // Zoomed, the picker has the room a person's pane gives it, for the states the shots keep.
    // Its column is capped at 560 x 640 and centred: unzoomed the pane is under a limit and is
    // filled, and a window taller and wider than the limits draws the capped column.
    picker_listed(&new_pane, &mut connection, &mut layouts, window, cx).await?;
    picker_column(window, &new_pane, cx)?;
    let size = window.update(cx, |_, w, _| w.viewport_size())?;
    window.update(cx, |c, win, _| {
        win.resize(gpui::size(gpui::px(1500.), gpui::px(1000.)));
        c.toggle_zoom(&new_pane);
    })?;
    for _ in 0..20 {
        tick(cx, 50).await;
        draw(window, None, cx)?;
    }
    let large = picker_column(window, &new_pane, cx)?;
    ensure!(large == (560., 640.), "in a 1500 x 1000 window the picker's column is {large:?}");
    window.update(cx, |c, win, _| {
        win.resize(size);
        c.toggle_zoom(&new_pane);
    })?;
    window.update(cx, |c, _, _| c.toggle_zoom(&new_pane))?;
    let (mut rest, total) = picker_listed(&new_pane, &mut connection, &mut layouts, window, cx).await?;
    // The zoom animates the pane into place; the rects are measured once two frames agree.
    for _ in 0..60 {
        tick(cx, 50).await;
        draw(window, None, cx)?;
        let now = picker_state(window, &new_pane, cx)?;
        let settled = now["button_row"] == rest["button_row"] && now["field"] == rest["field"];
        rest = now;
        if settled {
            break;
        }
    }
    let listed: Vec<String> = picker_ids(&rest).into_iter().filter(|id| id.starts_with("artifact:")).collect();
    // The project's two artifacts; the fixture's machine file names none.
    ensure!(listed == ["artifact:project/fixture-html", "artifact:project/fixture-page"], "the picker listed artifacts {listed:?}");
    ensure!(picker_ids(&rest).iter().any(|id| id == "plugin:kennel/kennel"), "the picker lists no Harness plugin pane: {:?}", picker_ids(&rest));
    ensure!(rest["groups"].as_array().is_some_and(|g| g.iter().any(|g| g["plugin"] == "counter" && g["icon"] == "rocket")), "the counter plugin's own icon is missing: {}", rest["groups"]);
    ensure!(rest["field_focused"] == true && rest["query"] == "" && rest["count"] == "↩ Terminal", "the picker at rest: {rest}");
    ensure!(rest["button_row"].is_array() && rest["field"].is_array(), "the picker recorded no rects: {rest}");
    let rects = |v: &Value| (v["button_row"].clone(), v["field"].clone());
    draw(window, Some(output.join("client-picker-rest.png")), cx)?;
    for ch in "html".chars() {
        native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch)}));
        tick(cx, 30).await;
    }
    draw(window, None, cx)?;
    let typing = picker_state(window, &new_pane, cx)?;
    let typed_rows = picker_ids(&typing);
    ensure!(typing["query"] == "html" && typed_rows.first().map(String::as_str) == Some("artifact:project/fixture-html") && typing["selected"] == 0, "typing html left {typing}");
    ensure!(typing["count"] == format!("{} of {total}", typed_rows.len()), "the typing count reads {}", typing["count"]);
    ensure!(rects(&typing) == rects(&rest), "typing moved the buttons or the field: {:?} then {:?}", rects(&rest), rects(&typing));
    draw(window, Some(output.join("client-picker-typing.png")), cx)?;
    for _ in 0..4 {
        native.call(json!({"op":"post_key","text":"\u{7f}","code":51}));
        tick(cx, 30).await;
    }
    for ch in "xqzv".chars() {
        native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch)}));
        tick(cx, 30).await;
    }
    draw(window, None, cx)?;
    let no_match = picker_state(window, &new_pane, cx)?;
    ensure!(no_match["query"] == "xqzv" && picker_ids(&no_match).is_empty() && no_match["count"] == format!("0 of {total}"), "no match left {no_match}");
    ensure!(rects(&no_match) == rects(&rest), "no match moved the buttons or the field: {:?} then {:?}", rects(&rest), rects(&no_match));
    draw(window, Some(output.join("client-picker-no-match.png")), cx)?;
    // Esc clears the query, then gives the keys back to the pane, which stays empty.
    native.call(json!({"op":"post_key","text":"\u{1b}","code":53}));
    tick(cx, 50).await;
    let cleared = picker_state(window, &new_pane, cx)?;
    ensure!(cleared["query"] == "" && cleared["field_focused"] == true, "the first Esc left {cleared}");
    native.call(json!({"op":"post_key","text":"\u{1b}","code":53}));
    tick(cx, 50).await;
    draw(window, None, cx)?;
    let left = picker_state(window, &new_pane, cx)?;
    let kind_now = window.update(cx, |c, _, _| c.spaces.shown_pane(&new_pane).map(|l| l.kind.clone()))?;
    ensure!(left["field_focused"] == false && kind_now.as_deref() == Some("empty"), "the second Esc left {left} with the pane {kind_now:?}");
    // No agent found: every agent button stays in its slot, dimmed, and nothing moves.
    let agents = window.update(cx, |c, _, _| c.agents.clone())?;
    window.update(cx, |c, _, _| c.agents.iter_mut().for_each(|a| a.found = false))?;
    draw(window, None, cx)?;
    draw(window, None, cx)?;
    let no_agents = picker_state(window, &new_pane, cx)?;
    let buttons_off: Vec<bool> = no_agents["buttons"].as_array().map(|b| b.iter().map(|x| x["enabled"] == true).collect()).unwrap_or_default();
    // Five tiles: Terminal, the agents (off), then Browser and Files.
    let want: Vec<bool> = std::iter::once(true).chain(agents.iter().map(|_| false)).chain([true, true]).take(5).collect();
    ensure!(buttons_off == want, "with no agent found the buttons are {}", no_agents["buttons"]);
    ensure!(rects(&no_agents) == rects(&rest), "no agents moved the buttons or the field: {:?} then {:?}", rects(&rest), rects(&no_agents));
    // The field back in focus, as a press on it gives, for the no-agents shot at rest.
    let field = no_agents["field"].as_array().cloned().unwrap_or_default();
    let field_at = [field[0].as_f64().unwrap_or(0.) + field[2].as_f64().unwrap_or(0.) / 2., field[1].as_f64().unwrap_or(0.) + field[3].as_f64().unwrap_or(0.) / 2.];
    native.call(json!({"op":"post_mouse","kind":"down","point":field_at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":field_at}));
    tick(cx, 100).await;
    draw(window, None, cx)?;
    ensure!(picker_state(window, &new_pane, cx)?["field_focused"] == true, "a press on the field did not give it the keys");
    draw(window, Some(output.join("client-picker-no-agents.png")), cx)?;
    window.update(cx, |c, _, _| c.agents = agents.clone())?;
    draw(window, None, cx)?;
    window.update(cx, |c, _, _| c.toggle_zoom(&new_pane))?;
    draw(window, None, cx)?;
    // Each of the other ways out, in a pane of its own split from this one: harness → Return opens
    // kennel's Harness plugin pane; Return at rest opens Terminal; ⌘N (the last button) opens Browser.
    let mut opened_kinds = vec![];
    for (how, want) in [("harness", "plugin"), ("return", "terminal"), ("cmd", "browser")] {
        let out = run(&["pane", "split", &new_pane, "down"])?;
        ensure!(out.status.success(), "pane split failed: {}", String::from_utf8_lossy(&out.stderr));
        let other = String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or_default().trim().to_owned();
        let (_, _) = picker_listed(&other, &mut connection, &mut layouts, window, cx).await?;
        window.update(cx, |c, _, _| c.focus_pane(&other))?;
        match how {
            "harness" => {
                for ch in "harness".chars() {
                    native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch)}));
                    tick(cx, 30).await;
                }
                let first = picker_ids(&picker_state(window, &other, cx)?).first().cloned();
                ensure!(first.as_deref() == Some("plugin:kennel/kennel"), "harness ranks {first:?} first");
                native.call(json!({"op":"post_key","text":"\r","code":36}));
            }
            "return" => {
                native.call(json!({"op":"post_key","text":"\r","code":36}));
            }
            _ => {
                let n = (agents.len() + 2).to_string();
                let ch = n.chars().next().unwrap_or('2');
                native.call(json!({"op":"post_key","text":n,"code":keycode(ch),"command":true}));
            }
        }
        let mut kind = None;
        for _ in 0..100 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            kind = window.update(cx, |c, _, _| c.spaces.shown_pane(&other).map(|l| l.kind.clone()))?;
            if kind.as_deref() == Some(want) {
                break;
            }
        }
        ensure!(kind.as_deref() == Some(want), "{how} in the picker left the pane {kind:?}, not {want}");
        opened_kinds.push(json!({"how": how, "kind": kind}));
        let closed = run(&["pane", "close", &other])?;
        ensure!(closed.status.success(), "pane close failed: {}", String::from_utf8_lossy(&closed.stderr));
        for _ in 0..50 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            if window.update(cx, |c, _, _| c.spaces.shown_pane(&other).is_none())? {
                break;
            }
        }
    }
    // html and Return in the first pane: the artifact opens there.
    window.update(cx, |c, _, _| c.focus_pane(&new_pane))?;
    for ch in "html".chars() {
        native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch)}));
        tick(cx, 30).await;
    }
    native.call(json!({"op":"post_key","text":"\r","code":36}));
    let mut kind_after = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        kind_after = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| p.leaf.id == new_pane).map(|p| (p.leaf.kind, p.leaf.label)))?;
        if kind_after.as_ref().is_some_and(|(k, _)| k == "web") {
            break;
        }
    }
    ensure!(kind_after == Some(("web".into(), "fixture-html".into())), "after Return the pane is {kind_after:?}");
    ensure!(window.update(cx, |c, _, _| c.pane_picker(&new_pane).is_none())?, "the picker stayed after opening an artifact");
    draw(window, None, cx)?;
    let opened = wait(&native, "the artifact opened from the picker", |s| web_ready(s, &new_pane), cx).await?;
    let opened_address = opened["panes"][new_pane.as_str()]["url"].as_str().unwrap_or("").to_owned();
    ensure!(opened_address == format!("wheel-page://pages/artifacts/{new_pane}/"), "the opened pane's address is {opened_address:?}");
    draw(window, Some(output.join("client-picker-opened.png")), cx)?;
    // The pages' own pixels: the reloaded HTML artifact and the one the picker opened.
    shot(&native, &output.join("web"), cx).await?;
    let web_report = json!({"pane": html_pane, "address": address, "http_status": http_status, "store": store, "client_state": seen_text.trim(),
        "loads_before_change": loads_before, "reloads": reloads, "title_after_change": title_after,
        "picker": {"pane": new_pane, "listed": listed, "total": total, "rest": rest, "typing": typing, "no_match": no_match, "no_agents": no_agents, "opened": opened_kinds, "kind_after": kind_after, "opened_address": opened_address}});
    Ok((Run { connection, layouts, window, native, markers, output }, web_report))
}

/// The browser pane: `wheel pane page`, console, eval, dom, shot and record, the address
/// field, back, and a failed load.
async fn browser_pane(run: Run, native_panes: Vec<(String, String)>, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let press = |native: &Native, b: (f32, f32, f32, f32)| {
        let p = [f64::from(b.0 + b.2 / 2.), f64::from(b.1 + b.3 / 2.)];
        native.call(json!({"op":"post_mouse","kind":"down","point":p}));
        native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    };
    // The browser pane: `wheel pane page` sends it to a file page through wheeld; the page's
    // console reaches wheeld; `eval`, `dom`, `shot` (the pane and one element) and `record` run in
    // the pane's page; an address typed into the GPUI-drawn field goes through wheeld; Back goes
    // back; none of them moves the home the layout holds; a missing file shows the failure
    // card in place of the page, and the next page clears it.
    let browser_pane = native_panes.iter().find(|p| p.1 == "browser").map(|p| p.0.clone()).ok_or_else(|| anyhow::anyhow!("no browser pane"))?;
    let pages = PathBuf::from(std::env::var("WHEEL_CLIENT_PAGES")?);
    let (one, two) = (pages.join("one.html"), pages.join("two.html"));
    let state_of = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.browser_state(&browser_pane).cloned());
    ensure!(state_of(cx)?.is_some_and(|s| s.address == "about:blank"), "the browser pane's chrome state before any page: {:?}", state_of(cx)?);
    let (ok, page_out, page_err) = run_pumped(&["pane", "page", &browser_pane, &one.to_string_lossy()], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane page failed: {page_out}{page_err}");
    let one_url = format!("file://{}", one.display());
    ensure!(page_out == one_url, "pane page printed {page_out:?}, wanted {one_url:?}");
    let mut on_one = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if let Some(s) = state_of(cx)?.filter(|s| s.url == one_url && s.title == "Fixture page one" && !s.loading) {
            on_one = Some(s);
            break;
        }
    }
    let last_state = state_of(cx)?;
    let on_one = on_one.ok_or_else(|| anyhow::anyhow!("the browser pane never reached page one: {last_state:?}"))?;
    draw(window, None, cx)?;
    draw(window, Some(output.join("client-browser.png")), cx)?;
    let leaf_url = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| p.leaf.id == browser_pane).and_then(|p| p.leaf.url));
    // The layout holds the pane's home; `pane page` moves the browser and leaves the home where it was.
    ensure!(leaf_url(cx)?.as_deref() == Some("about:blank"), "pane page moved the home: {:?}", leaf_url(cx)?);
    let title_shown = window.update(cx, |c, _, _| c.browser_state(&browser_pane).map(wheel_gpui::browser::title))?;
    ensure!(title_shown.as_deref() == Some("Fixture page one"), "the pane's title reads {title_shown:?}");
    // `wheel pane reload` loads the page the browser is on again: a mark set in the page is gone,
    // and the browser is still on page one.
    let (ok, mark_out, mark_err) = run_pumped(&["pane", "eval", &browser_pane, "window.__reloadMark = 1"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane eval setting the mark: {mark_out}{mark_err}");
    let (ok, _, reload_err) = run_pumped(&["pane", "reload", &browser_pane], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane reload on the browser: {reload_err}");
    let mut fresh = String::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if state_of(cx)?.is_some_and(|s| s.url == one_url && !s.loading) {
            let (ok, out, _) = run_pumped(&["pane", "eval", &browser_pane, "typeof window.__reloadMark"], &mut connection, &mut layouts, window, cx).await?;
            fresh = out;
            if ok && fresh.contains("undefined") {
                break;
            }
        }
    }
    ensure!(fresh.contains("undefined"), "the browser did not load its page again: the mark reads {fresh:?}, state {:?}", state_of(cx)?);
    ensure!(state_of(cx)?.is_some_and(|s| s.url == one_url), "the reload left page one: {:?}", state_of(cx)?);
    let (ok, console_out, console_err) = run_pumped(&["pane", "console", &browser_pane], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && console_out.contains("hello from one") && console_out.contains("careful from one"), "pane console: {console_out}{console_err}");
    let (ok, eval_out, eval_err) = run_pumped(&["pane", "eval", &browser_pane, "1 + 2"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && eval_out == "3", "pane eval 1 + 2: {eval_out}{eval_err}");
    let (ok, eval_title, _) = run_pumped(&["pane", "eval", &browser_pane, "document.title"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && eval_title == "\"Fixture page one\"", "pane eval document.title: {eval_title}");
    // Arrow keys in a textarea the web view holds the keyboard for: each reaches the page as
    // keydown and keyup only and moves the caret; none types text (0x1C-0x1F, wheel-81ml).
    let setup = "(() => { const t = document.createElement('textarea'); t.id = 'arrows'; t.value = 'abc'; document.body.append(t); window.arrowEvents = [];
        for (const k of ['keydown', 'keyup', 'keypress', 'beforeinput', 'textInput', 'input']) t.addEventListener(k, e => arrowEvents.push(k + ':' + (e.key ?? e.data ?? '')));
        t.focus(); t.setSelectionRange(3, 3); return document.activeElement.id; })()";
    let (ok, focused, focus_err) = run_pumped(&["pane", "eval", &browser_pane, setup], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && focused == "\"arrows\"", "the textarea did not take focus: {focused}{focus_err}");
    native.focus(&browser_pane);
    tick(cx, 100).await;
    let mut caret_after = Vec::new();
    for (key, text, code) in [("ArrowLeft", "\u{F702}", 123), ("ArrowRight", "\u{F703}", 124), ("ArrowUp", "\u{F700}", 126), ("ArrowDown", "\u{F701}", 125)] {
        native.call(json!({"op":"post_key","text":text,"code":code,"function":true}));
        tick(cx, 100).await;
        let (_, caret, _) = run_pumped(&["pane", "eval", &browser_pane, "document.getElementById('arrows').selectionStart"], &mut connection, &mut layouts, window, cx).await?;
        caret_after.push((key, caret));
    }
    let (_, arrow_value, _) = run_pumped(&["pane", "eval", &browser_pane, "document.getElementById('arrows').value"], &mut connection, &mut layouts, window, cx).await?;
    let (_, arrow_events, _) = run_pumped(&["pane", "eval", &browser_pane, "arrowEvents.join(' ')"], &mut connection, &mut layouts, window, cx).await?;
    let carets: Vec<&str> = caret_after.iter().map(|(_, c)| c.as_str()).collect();
    let arrows_report = json!({"value": arrow_value, "events": arrow_events, "caret": caret_after.iter().map(|(k, c)| json!([k, c])).collect::<Vec<_>>()});
    // Cut, copy and paste in the same textarea: ⌘C, ⌘X and ⌘V fire the page's copy, cut and paste
    // events and move the text through the pasteboard (wheel-dxzg): the check's private one, which
    // no other process writes.
    let clip_setup = "(() => { const t = document.getElementById('arrows'); t.value = 'hello world'; window.clipEvents = [];
        for (const k of ['copy', 'cut', 'paste']) t.addEventListener(k, () => clipEvents.push(k));
        t.focus(); t.setSelectionRange(0, 5); return document.activeElement.id; })()";
    let (_, clip_focused, _) = run_pumped(&["pane", "eval", &browser_pane, clip_setup], &mut connection, &mut layouts, window, cx).await?;
    let pasteboard = wheel_gpui::appkit::clipboard::text;
    wheel_gpui::appkit::clipboard::set_text("");
    // Each key the page leaves unhandled sends its command on past GPUI's view, where WebKit learns it
    // was unhandled and hands the key to the Edit menu.
    let passed_on = || native.status()["commands_passed_on"].as_u64().unwrap_or(0);
    let passed_before = passed_on();
    let copy_claim = native.call(json!({"op":"post_key","text":"c","code":8,"command":true}))["claimed_by"].clone();
    tick(cx, 200).await;
    let passed_after_copy = passed_on();
    let copy_path = native.call(json!({"op":"menu_key","key":"c"}));
    tick(cx, 200).await;
    let after_copy = pasteboard();
    run_pumped(&["pane", "eval", &browser_pane, "document.getElementById('arrows').setSelectionRange(6, 11)"], &mut connection, &mut layouts, window, cx).await?;
    let cut_claim = native.call(json!({"op":"post_key","text":"x","code":7,"command":true}))["claimed_by"].clone();
    tick(cx, 200).await;
    let passed_after_cut = passed_on();
    let cut_path = native.call(json!({"op":"menu_key","key":"x"}));
    tick(cx, 200).await;
    let after_cut = pasteboard();
    let (_, value_after_cut, _) = run_pumped(&["pane", "eval", &browser_pane, "document.getElementById('arrows').value"], &mut connection, &mut layouts, window, cx).await?;
    run_pumped(&["pane", "eval", &browser_pane, "document.getElementById('arrows').setSelectionRange(6, 6)"], &mut connection, &mut layouts, window, cx).await?;
    let paste_claim = native.call(json!({"op":"post_key","text":"v","code":9,"command":true}))["claimed_by"].clone();
    tick(cx, 200).await;
    let passed_after_paste = passed_on();
    let paste_path = native.call(json!({"op":"menu_key","key":"v"}));
    tick(cx, 200).await;
    let (_, value_after_paste, _) = run_pumped(&["pane", "eval", &browser_pane, "document.getElementById('arrows').value"], &mut connection, &mut layouts, window, cx).await?;
    let (_, clip_events, _) = run_pumped(&["pane", "eval", &browser_pane, "clipEvents.join(' ')"], &mut connection, &mut layouts, window, cx).await?;
    let clipboard_report = json!({"pasteboard": wheel_gpui::appkit::clipboard::name(), "claimed_by": [copy_claim, cut_claim, paste_claim], "menu": [copy_path, cut_path, paste_path], "focused": clip_focused, "after_copy": after_copy, "after_cut": after_cut, "value_after_cut": value_after_cut, "value_after_paste": value_after_paste, "events": clip_events,
        "commands_passed_on": [passed_before, passed_after_copy, passed_after_cut, passed_after_paste], "last_command_passed_on": native.status()["last_command_passed_on"]});
    eprintln!("keys report: arrows {arrows_report} clipboard {clipboard_report}");
    ensure!(arrow_value == "\"abc\"", "arrow keys typed into the textarea: value {arrow_value}, events {arrow_events}");
    ensure!(arrow_events == "\"keydown:ArrowLeft keyup:ArrowLeft keydown:ArrowRight keyup:ArrowRight keydown:ArrowUp keyup:ArrowUp keydown:ArrowDown keyup:ArrowDown\"", "arrow keys reached the page as: {arrow_events}");
    ensure!(carets == ["2", "3", "0", "3"], "the caret after left, right, up, down: {caret_after:?}");
    // WebKit takes ⌘C, ⌘X and ⌘V as key equivalents (and hands each to the menu when the page
    // leaves it); GPUI's view answering them instead means the menu never hears of them.
    ensure!([&copy_claim, &cut_claim, &paste_claim].iter().all(|c| **c == json!("WKWebView")), "⌘C, ⌘X and ⌘V were claimed by {copy_claim}, {cut_claim}, {paste_claim}, not the web view");
    ensure!(passed_before < passed_after_copy && passed_after_copy < passed_after_cut && passed_after_cut < passed_after_paste,
        "⌘C, ⌘X and ⌘V left unhandled by the page did not each send a command past the client's view, so WebKit never hands them to the Edit menu: {clipboard_report}");
    let sent: Vec<(Value, Value, Value)> =[&copy_path, &cut_path, &paste_path].iter().map(|m| (m["item"].clone(), m["sent"].clone(), m["target"].clone())).collect();
    ensure!(sent == [("Copy", "WKWebView"), ("Cut", "WKWebView"), ("Paste", "WKWebView")].map(|(i, t)| (json!(i), json!(true), json!(t))), "the Edit menu's ⌘C, ⌘X and ⌘V: {sent:?}");
    ensure!(clipboard_report["pasteboard"].as_str().is_some_and(|n| n.starts_with("com.piercemakes.wheel.hidden.")), "the check copied to {}, not its private pasteboard", clipboard_report["pasteboard"]);
    ensure!(clip_events == "\"copy cut paste\"" && after_copy.as_deref() == Some("hello") && after_cut.as_deref() == Some("world")
        && value_after_cut == "\"hello \"" && value_after_paste == "\"hello world\"", "cut, copy and paste in the browser pane: {clipboard_report}");
    // Select All, Undo and Redo in the same textarea: the Edit menu's ⌘A sends `selectAll:` to the
    // web view, and its ⌘Z and ⇧⌘Z reach NSWindow's undo stack, where WebKit records its edits
    // (GPUI's view hands them to GPUI only while it holds the keyboard itself).
    let read_area = "(() => { const t = document.getElementById('arrows'); return [t.value, t.selectionStart, t.selectionEnd].join('|'); })()";
    run_pumped(&["pane", "eval", &browser_pane, "(() => { const t = document.getElementById('arrows'); t.value = 'hello world'; t.focus(); t.setSelectionRange(0, 0); })()"], &mut connection, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_key","text":"a","code":0,"command":true}));
    let select_all_path = native.call(json!({"op":"menu_key","key":"a"}));
    tick(cx, 200).await;
    let (_, after_select_all, _) = run_pumped(&["pane", "eval", &browser_pane, read_area], &mut connection, &mut layouts, window, cx).await?;
    run_pumped(&["pane", "eval", &browser_pane, "(() => { const t = document.getElementById('arrows'); t.setSelectionRange(11, 11); document.execCommand('insertText', false, '!'); })()"], &mut connection, &mut layouts, window, cx).await?;
    let undo_path = native.call(json!({"op":"menu_key","key":"z"}));
    tick(cx, 200).await;
    let (_, after_undo, _) = run_pumped(&["pane", "eval", &browser_pane, read_area], &mut connection, &mut layouts, window, cx).await?;
    let redo_path = native.call(json!({"op":"menu_key","key":"z","shift":true}));
    tick(cx, 200).await;
    let (_, after_redo, _) = run_pumped(&["pane", "eval", &browser_pane, read_area], &mut connection, &mut layouts, window, cx).await?;
    let edit_report = json!({"menu": [&select_all_path, &undo_path, &redo_path], "after_select_all": after_select_all, "after_undo": after_undo, "after_redo": after_redo});
    eprintln!("keys report: select all, undo, redo {edit_report}");
    ensure!(select_all_path["item"] == "Select All" && select_all_path["sent"] == true && select_all_path["target"] == "WKWebView", "the Edit menu's ⌘A: {select_all_path}");
    ensure!(after_select_all == "\"hello world|0|11\"", "Select All in the browser pane left the textarea at {after_select_all}");
    ensure!(undo_path["item"] == "Undo" && undo_path["sent"] == true && redo_path["item"] == "Redo" && redo_path["sent"] == true, "the Edit menu's ⌘Z and ⇧⌘Z: {undo_path} {redo_path}");
    ensure!(after_undo.starts_with("\"hello world|") && after_redo.starts_with("\"hello world!|"), "undo and redo in the browser pane: {edit_report}");
    let (ok, _, _) = run_pumped(&["pane", "eval", &browser_pane, "document.getElementById('arrows').remove()"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "the arrows textarea could not be removed");
    let (ok, eval_throw, eval_throw_err) = run_pumped(&["pane", "eval", &browser_pane, "throw new Error('nope')"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(!ok && eval_throw_err.contains("nope"), "a throwing eval should fail with its message: ok={ok} {eval_throw} {eval_throw_err}");
    let (ok, dom_out, dom_err) = run_pumped(&["pane", "dom", &browser_pane, "h1"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && dom_out == "<h1 id=\"headline\">Fixture page one</h1>", "pane dom h1: {dom_out}{dom_err}");
    let (ok, dom_all, _) = run_pumped(&["pane", "dom", &browser_pane], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && dom_all.starts_with("<html>") && dom_all.contains("class=\"note\""), "pane dom: {}", &dom_all[..dom_all.len().min(200)]);
    let shot_path = output.join("browser-shot.png");
    let (ok, shot_out, shot_err) = run_pumped(&["pane", "shot", &browser_pane, &shot_path.to_string_lossy()], &mut connection, &mut layouts, window, cx).await?;
    let shot_bytes = std::fs::read(&shot_path).unwrap_or_default();
    ensure!(ok && shot_bytes.starts_with(b"\x89PNG") && shot_bytes.len() > 2000, "pane shot: ok={ok} {} bytes {shot_out}{shot_err}", shot_bytes.len());
    let element_path = output.join("browser-shot-h1.png");
    let (ok, el_out, el_err) = run_pumped(&["pane", "shot", &browser_pane, &element_path.to_string_lossy(), "--selector", "h1"], &mut connection, &mut layouts, window, cx).await?;
    let element_bytes = std::fs::read(&element_path).unwrap_or_default();
    ensure!(ok && element_bytes.starts_with(b"\x89PNG") && element_bytes.len() < shot_bytes.len(), "pane shot --selector h1: ok={ok} {} bytes (page {}) {el_out}{el_err}", element_bytes.len(), shot_bytes.len());
    let (ok, none_out, none_err) = run_pumped(&["pane", "shot", &browser_pane, &output.join("browser-none.png").to_string_lossy(), "--selector", "#nothing"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(!ok && none_err.contains("no element matches"), "a shot of nothing should fail: ok={ok} {none_out} {none_err}");
    let movie_path = output.join("browser.mp4");
    let (ok, record_out, record_err) = run_pumped(&["pane", "record", &browser_pane, &movie_path.to_string_lossy(), "--seconds", "1"], &mut connection, &mut layouts, window, cx).await?;
    let movie_bytes = std::fs::metadata(&movie_path).map(|m| m.len()).unwrap_or(0);
    ensure!(ok && movie_bytes > 1000, "pane record: ok={ok} {movie_bytes} bytes {record_out}{record_err}");
    let unseen = unseen_page(&browser_pane, &pages, &output, &state_of, &mut connection, &mut layouts, window, cx).await?;
    let (ok, back_out, back_err) = run_pumped(&["pane", "page", &browser_pane, &one.to_string_lossy()], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane page one after the moving page: {back_out}{back_err}");
    wait_for_page(&one_url, &state_of, &mut connection, &mut layouts, window, cx).await?;
    // The address field: a click starts editing the page's path; the path is replaced with page
    // two's and Return sends it to wheeld, which answers `opened`; the view goes there and
    // reports the page, so the layout follows.
    let field = window.update(cx, |c, _, _| c.control_bounds(&browser_pane, "browser:address"))?.ok_or_else(|| anyhow::anyhow!("the address field was not drawn"))?;
    press(&native, field);
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let editing = window.update(cx, |c, _, _| c.address_edit())?;
    ensure!(editing == Some((browser_pane.clone(), one.to_string_lossy().into_owned())), "after a click on the field the edit is {editing:?}");
    ensure!(native.status()["root_focused"] == true, "the GPUI view does not hold the keyboard while the field is edited");
    // Backspace carries DEL (0x7f) on a Mac keyboard; an uppercase letter and `_` (the temp dir's random suffix may hold one) are their keys with shift.
    for _ in 0..one.to_string_lossy().chars().count() {
        native.call(json!({"op":"post_key","text":"\u{7f}","code":51}));
    }
    tick(cx, 100).await;
    for ch in two.to_string_lossy().chars() {
        native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch),"shift":ch.is_ascii_uppercase() || ch == '_'}));
        tick(cx, 10).await;
    }
    draw(window, None, cx)?;
    let typed_draft = window.update(cx, |c, _, _| c.address_edit())?.map(|(_, d)| d);
    ensure!(typed_draft.as_deref() == Some(&*two.to_string_lossy()), "the typed address reads {typed_draft:?}");
    draw(window, Some(output.join("client-browser-typing.png")), cx)?;
    native.call(json!({"op":"post_key","text":"\r","code":36}));
    let two_url = format!("file://{}", two.display());
    let mut on_two = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if state_of(cx)?.is_some_and(|s| s.url == two_url && s.title == "Fixture page two") {
            on_two = true;
            break;
        }
    }
    ensure!(on_two, "typing page two's path did not move the pane: state {:?}", state_of(cx)?);
    ensure!(leaf_url(cx)?.as_deref() == Some("about:blank"), "a typed address moved the home: {:?}", leaf_url(cx)?);
    ensure!(window.update(cx, |c, _, _| c.address_edit())?.is_none(), "the field is still being edited after Return");
    let back = window.update(cx, |c, _, _| c.control_bounds(&browser_pane, "browser:back"))?.ok_or_else(|| anyhow::anyhow!("the back button was not drawn"))?;
    ensure!(state_of(cx)?.is_some_and(|s| s.can_go_back), "back is not enabled on page two");
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&browser_pane, "browser:more"))?.is_some(), "the browser row drew no ⋯ at full width");
    press(&native, back);
    let mut back_on_one = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if state_of(cx)?.is_some_and(|s| s.url == one_url && s.can_go_forward) {
            back_on_one = true;
            break;
        }
    }
    ensure!(back_on_one, "Back did not return to page one: state {:?}", state_of(cx)?);
    ensure!(leaf_url(cx)?.as_deref() == Some("about:blank"), "Back moved the home: {:?}", leaf_url(cx)?);
    // A file that does not exist: wheeld reads the path as a page, the load fails, and the failure
    // card takes the body with the web view hidden under it; the next page clears it.
    let missing = pages.join("missing.html");
    let (ok, missing_out, missing_err) = run_pumped(&["pane", "page", &browser_pane, &missing.to_string_lossy()], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane page on a missing file should still be read as a page: {missing_out}{missing_err}");
    let mut failure = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if let Some(f) = state_of(cx)?.and_then(|s| s.failure) {
            failure = Some(f);
            break;
        }
    }
    let last_state = state_of(cx)?;
    let failure = failure.ok_or_else(|| anyhow::anyhow!("the missing file showed no failure: {last_state:?}"))?;
    ensure!(failure.message.contains("no such file") && failure.address == missing.to_string_lossy(), "the failure reads {failure:?}");
    draw(window, None, cx)?;
    ensure!(native.status()["panes"][browser_pane.as_str()]["hidden"] == true, "the web view still shows under the failure card");
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&browser_pane, "browser:retry"))?.is_some(), "the failure card drew no Try Again");
    draw(window, Some(output.join("client-browser-failure.png")), cx)?;
    // WebKit stays on page one behind the card and reports it, so wheeld holds page one again and
    // another `pane page one` changes nothing (the Swift app behaves the same); page two clears it.
    let (ok, _, clear_err) = run_pumped(&["pane", "page", &browser_pane, &two.to_string_lossy()], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane page two after the failure: {clear_err}");
    let mut cleared = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if state_of(cx)?.is_some_and(|s| s.failure.is_none() && s.url == two_url && s.title == "Fixture page two") && native.status()["panes"][browser_pane.as_str()]["hidden"] == false {
            cleared = true;
            break;
        }
    }
    ensure!(cleared, "page two did not clear the failure: {:?}\nnative logs: {}", state_of(cx)?, native.status()["logs"]);
    shot(&native, &output.join("browser"), cx).await?;
    let browser_logs = native.status()["logs"].clone();
    let browser_rect = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| p.leaf.id == browser_pane).map(|p| [p.rect.x, p.rect.y, p.rect.w, p.rect.h]))?;
    let browser_report = json!({"arrows": arrows_report, "clipboard": clipboard_report, "pane": browser_pane, "rect": browser_rect, "page_printed": page_out, "state_on_one": on_one, "title_shown": title_shown, "console": console_out,
        "eval": {"sum": eval_out, "title": eval_title, "throw_error": eval_throw_err}, "dom_h1": dom_out, "dom_bytes": dom_all.len(),
        "shot_bytes": shot_bytes.len(), "shot_h1_bytes": element_bytes.len(), "shot_none_error": none_err, "record": {"bytes": movie_bytes, "printed": record_out}, "unseen": unseen,
        "typed": {"draft": typed_draft, "moved_to_two": on_two, "back_to_one": back_on_one}, "failure": failure, "cleared": cleared, "logs": browser_logs});
    Ok((Run { connection, layouts, window, native, markers, output }, browser_report))
}

/// Pump until the browser pane is on `url` and done loading.
async fn wait_for_page(url: &str, state_of: &dyn Fn(&mut AsyncApp) -> Result<Option<wheel_gpui::native::BrowserState>>, connection: &mut Connection, layouts: &mut usize, window: ClientWindow, cx: &mut AsyncApp) -> Result<()> {
    for _ in 0..100 {
        pump(connection, 100, layouts, window, cx).await?;
        if state_of(cx)?.is_some_and(|s| s.url == url && !s.loading) {
            return Ok(());
        }
    }
    anyhow::bail!("the browser pane never reached {url}: {:?}", state_of(cx)?)
}

/// The left edge, in pixels, of the moving page's orange box on the row `y` of a picture; None when no pixel is orange.
fn orange_left(png: &std::path::Path, y: u32) -> Result<Option<u32>> {
    let image = image::open(png)?.to_rgba8();
    let y = y.min(image.height().saturating_sub(1));
    Ok((0..image.width()).find(|&x| {
        let [r, g, b, _] = image.get_pixel(x, y).0;
        r > 220 && (100..=160).contains(&g) && b < 60
    }))
}

/// A page no window shows, pictured as a visible page (`capture.rs`): the check's window is never
/// shown, so the moving page counts hidden and runs no animation frame until a shot or a recording
/// holds it. Two shots 400 ms apart catch the sliding box in two places, the page ran animation
/// frames and saw itself visible while pictured and hidden again after, the picture is the page's
/// width at the pixel density it saw, the compositor's picture holds the box, a composite recording
/// writes frames, and a recording of a page that draws one colour fails instead of writing it.
#[allow(clippy::too_many_arguments)]
async fn unseen_page(
    pane: &str,
    pages: &std::path::Path,
    output: &std::path::Path,
    state_of: &dyn Fn(&mut AsyncApp) -> Result<Option<wheel_gpui::native::BrowserState>>,
    connection: &mut Connection,
    layouts: &mut usize,
    window: ClientWindow,
    cx: &mut AsyncApp,
) -> Result<Value> {
    let (moving, still) = (pages.join("moving.html"), pages.join("still.html"));
    let (ok, out, err) = run_pumped(&["pane", "page", pane, &moving.to_string_lossy()], connection, layouts, window, cx).await?;
    ensure!(ok, "pane page on the moving page: {out}{err}");
    wait_for_page(&format!("file://{}", moving.display()), state_of, connection, layouts, window, cx).await?;
    let (_, before, _) = run_pumped(&["pane", "eval", pane, "document.visibilityState"], connection, layouts, window, cx).await?;
    ensure!(before == "\"hidden\"", "the check's window is never shown, yet the page reads {before}");
    let (_, frames_before, _) = run_pumped(&["pane", "eval", pane, "seen.frames"], connection, layouts, window, cx).await?;
    let (first, second) = (output.join("unseen-a.png"), output.join("unseen-b.png"));
    let (ok, out, err) = run_pumped(&["pane", "shot", pane, &first.to_string_lossy()], connection, layouts, window, cx).await?;
    ensure!(ok, "the first shot of the unseen page: {out}{err}");
    tick(cx, 400).await;
    let (ok, out, err) = run_pumped(&["pane", "shot", pane, &second.to_string_lossy()], connection, layouts, window, cx).await?;
    ensure!(ok, "the second shot of the unseen page: {out}{err}");
    let (_, seen, _) = run_pumped(&["pane", "eval", pane, "JSON.stringify(seen)"], connection, layouts, window, cx).await?;
    let seen: Value = serde_json::from_str(&serde_json::from_str::<String>(&seen)?)?;
    let (_, after, _) = run_pumped(&["pane", "eval", pane, "document.visibilityState"], connection, layouts, window, cx).await?;
    let (_, width, _) = run_pumped(&["pane", "eval", pane, "innerWidth"], connection, layouts, window, cx).await?;
    let frames_before: u64 = frames_before.parse()?;
    let frames = seen["frames"].as_u64().unwrap_or(0);
    let states: Vec<String> = seen["states"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default();
    let visible = states.iter().find(|s| s.starts_with("visible ")).cloned();
    ensure!(visible.is_some(), "the page never saw itself visible while pictured: {states:?}");
    // Each shot waits for two of the page's frames (`NEXT_FRAME` in webkit/src/pages.rs) and may hold it for no more.
    ensure!(frames >= frames_before + 4, "the page ran {} animation frames across two shots", frames - frames_before);
    ensure!(after == "\"hidden\"", "the page reads {after} once the shots are done");
    let scale: f64 = visible.as_deref().and_then(|s| s.split(' ').nth(1)).and_then(|s| s.parse().ok()).unwrap_or(0.);
    let width: f64 = width.parse()?;
    let shot_width = image::image_dimensions(&first)?.0;
    ensure!((f64::from(shot_width) - width * scale).abs() <= 1., "the shot is {shot_width} px wide for a page {width} pt wide at {scale} px a point");
    let row = (50. * scale) as u32;
    let (a, b) = (orange_left(&first, row)?, orange_left(&second, row)?);
    ensure!(a.is_some() && b.is_some() && a != b, "the box did not move between the two shots: at {a:?} then {b:?}");
    let composite = output.join("unseen-composite.png");
    let (ok, out, err) = run_pumped(&["pane", "shot", pane, &composite.to_string_lossy(), "--composite"], connection, layouts, window, cx).await?;
    ensure!(ok, "the composite shot: {out}{err}");
    let composite_left = orange_left(&composite, row)?;
    ensure!(composite_left.is_some(), "the compositor's picture has no box on row {row}");
    let movie = output.join("unseen-composite.mp4");
    let (ok, filmed, err) = run_pumped(&["pane", "record", pane, &movie.to_string_lossy(), "--seconds", "1", "--composite"], connection, layouts, window, cx).await?;
    let composite_frames: u64 = filmed.split(' ').nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
    ensure!(ok && composite_frames >= 20, "the composite recording: {filmed}{err}");
    let (ok, out, err) = run_pumped(&["pane", "page", pane, &still.to_string_lossy()], connection, layouts, window, cx).await?;
    ensure!(ok, "pane page on the still page: {out}{err}");
    wait_for_page(&format!("file://{}", still.display()), state_of, connection, layouts, window, cx).await?;
    let blank = output.join("unseen-still.mp4");
    let (ok, out, blank_err) = run_pumped(&["pane", "record", pane, &blank.to_string_lossy(), "--seconds", "1"], connection, layouts, window, cx).await?;
    ensure!(!ok && blank_err.contains("one solid colour") && !blank.exists(), "a recording of one colour should fail and write nothing: ok={ok} {out} {blank_err}");
    Ok(json!({"before": before, "after": after, "states": states, "frames": frames - frames_before, "box": [a, b], "composite_box": composite_left,
        "shot_width": shot_width, "page_width": width, "scale": scale, "composite_recording": filmed, "still_recording": blank_err}))
}

/// The fixture's plugin panes, the component gallery (every component, option and modifier the client
/// draws), opened one after another in one pane of a session on the
/// fixture's plugins project and run by GPUI: each reaches a drawn state with no error and no
/// unsupported component and shows its own content, and the gallery's Canvases take real pointer events. The assertions read the pane through the `plugin` op as GPUI answers it
/// (`Client::plugin_op`, the debug server's `/plugin?action=state`), and the pictures are GPUI's own draw.
async fn plugin_panes(run: Run, first_session: Option<String>, first_space: Option<String>, native_panes: Vec<(String, String)>, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let (session, pane) = (std::env::var("WHEEL_CLIENT_PLUGINS_SESSION")?, std::env::var("WHEEL_CLIENT_PLUGINS_PANE")?);
    // Each entry is `<plugin>/<pane>`.
    let names: Vec<String> = serde_json::from_str(&std::env::var("WHEEL_CLIENT_PLUGIN_PANES")?)?;
    switch_session(window, &session, cx).await?;
    ensure!(shown(window, cx)?.0.as_deref() == Some(session.as_str()), "clicking the Plugins session shows {:?}", shown(window, cx)?);
    let op = |args: Value, cx: &mut AsyncApp| plugin_op(window, &pane, args, cx);
    let state = |cx: &mut AsyncApp| plugin_op(window, &pane, json!({"action":"state"}), cx);
    let components = |s: &Value| s["components"].as_array().cloned().unwrap_or_default();
    let texts = |s: &Value| components(s).iter().filter_map(|c| c["text"].as_str().map(str::to_owned)).collect::<Vec<_>>();
    let page_picture = |path: &std::path::Path, cx: &mut AsyncApp| -> Result<u64> {
        draw(window, None, cx)?;
        let body = plugin_body(window, &pane, cx)?;
        cut_picture(window, body, body, path, cx)?;
        Ok(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0))
    };
    let mut report = serde_json::Map::new();
    for entry in &names {
        let (plugin, name) = entry.split_once('/').ok_or_else(|| anyhow::anyhow!("plugin pane {entry:?} is not <plugin>/<pane>"))?;
        let name = name.to_owned();
        let (ok, _, err) = run_pumped(&["pane", "kind", &pane, "plugin", "--plugin", plugin, "--plugin-pane", &name], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "pane kind plugin {entry}: {err}");
        host_plugin(&mut connection, &mut layouts, window, &pane, entry, cx).await?;
        plugin_settled(&mut connection, &mut layouts, window, &pane, &name, cx).await?;
        let seen = state(cx)?;
        ensure!(seen["ok"] == true && seen["error"].is_null(), "the {name} plugin pane's state: {seen}");
        let png = output.join(format!("client-plugin-{name}.png"));
        draw(window, Some(png.clone()), cx)?;
        let bytes = std::fs::metadata(&png).map(|m| m.len()).unwrap_or(0);
        ensure!(bytes > 5000, "the {name} plugin pane's picture is missing: {} ({bytes} bytes)", png.display());
        let mut entry = json!({"components": components(&seen).len(), "texts": texts(&seen).into_iter().take(6).collect::<Vec<_>>(), "png_bytes": bytes});
        entry["gpui_preview"] = plugin_picture(window, &output, &pane, &name, cx)?;
        eprintln!("wheel-gpui: plugin pane {plugin}/{name}: {} components, texts {:?}", components(&seen).len(), texts(&seen).into_iter().take(4).collect::<Vec<_>>());
        // Each of these runs its pane's script afresh and ends it.
        if name == "gallery" {
            entry["gpui_canvas"] = canvas_in_gpui(&mut connection, &mut layouts, window, &output, &pane, &name, cx).await?;
        }
        if name == "gallery" {
            entry["gpui"] = gallery_in_gpui(&mut connection, &mut layouts, window, &output, &pane, cx).await?;
        }
        report.insert(name.clone(), entry);
    }
    // A plugin pane taller than the pane, holding nothing that fills it, scrolls as a whole: scrolled to the bottom its last row is inside the view.
    let rows: u64 = std::env::var("WHEEL_CLIENT_TALL_ROWS")?.parse()?;
    let (ok, _, err) = run_pumped(&["pane", "kind", &pane, "plugin", "--plugin", "tall", "--plugin-pane", "tall"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane kind plugin tall/tall: {err}");
    host_plugin(&mut connection, &mut layouts, window, &pane, "tall/tall", cx).await?;
    let last = format!("Row {rows}");
    let mut tall = Value::Null;
    for _ in 0..200 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        tall = state(cx)?;
        if texts(&tall).contains(&last) && tall["scroll"]["content"].as_f64().is_some_and(|c| c > 0.0) {
            break;
        }
    }
    ensure!(texts(&tall).contains(&last) && tall["error"].is_null(), "the tall plugin pane never drew {last}: error {} texts {}", tall["error"], texts(&tall).len());
    let (content, visible) = (tall["scroll"]["content"].as_f64().unwrap_or(0.0), tall["scroll"]["visible"].as_f64().unwrap_or(0.0));
    ensure!(tall["fills"] == false && content > visible && visible > 0.0 && tall["scroll"]["offset"].as_f64() == Some(0.0), "the tall pane should scroll from the top: fills {} scroll {}", tall["fills"], tall["scroll"]);
    let top = output.join("client-plugin-tall-top.png");
    page_picture(&top, cx)?;
    let sent = op(json!({"action":"scroll","to":"bottom"}), cx)?;
    ensure!(sent["ok"] == true, "the tall pane refused a scroll to the bottom: {sent}");
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        tall = state(cx)?;
        if tall["scroll"]["offset"].as_f64().is_some_and(|o| o > 0.0) {
            break;
        }
    }
    let offset = tall["scroll"]["offset"].as_f64().unwrap_or(0.0);
    ensure!(offset > 0.0 && (offset + visible - content).abs() < 1.5, "scrolled to the bottom the tall pane should end at its content: offset {offset} visible {visible} content {content}");
    let png = output.join("client-plugin-tall-bottom.png");
    let bytes = page_picture(&png, cx)?;
    ensure!(bytes > 5000 && std::fs::read(&png)? != std::fs::read(&top)?, "the scrolled tall pane's picture is missing or equals the top's: {} ({bytes} bytes)", png.display());
    // `to=top` returns to offset 0, then `dy=100` moves down by 100 points from there.
    for (body, want) in [(json!({"to":"top"}), 0.0), (json!({"dy":100.0}), 100.0)] {
        let mut request = json!({"action":"scroll"});
        request.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
        let sent = op(request, cx)?;
        ensure!(sent["ok"] == true, "the tall pane refused {body}: {sent}");
        for _ in 0..100 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            draw(window, None, cx)?;
            tall = state(cx)?;
            if tall["scroll"]["offset"].as_f64().is_some_and(|o| (o - want).abs() < 1.5) {
                break;
            }
        }
        let now = tall["scroll"]["offset"].as_f64().unwrap_or(-1.0);
        ensure!((now - want).abs() < 1.5, "after {body} the tall pane's offset should be {want}: {now}");
    }
    window.update(cx, |c, _, _| c.end_plugin(&pane))?;
    // A failing script's error shows beside the title: the title keeps one width whatever the error's length, and the error is cut to what is left.
    let mut headers = Vec::new();
    for name in ["errshort", "errlong1"] {
        let (ok, _, err) = run_pumped(&["pane", "kind", &pane, "plugin", "--plugin", name, "--plugin-pane", name], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "pane kind plugin {name}/{name}: {err}");
        let mut seen = None;
        for _ in 0..100 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            draw(window, None, cx)?;
            let found = window.update(cx, |c, _, _| (c.control_bounds(&pane, "pane-title"), c.control_bounds(&pane, "plugin-error")))?;
            if found.0.is_some() && found.1.is_some() {
                seen = Some(found);
                break;
            }
        }
        let (title, shown) = seen.ok_or_else(|| anyhow::anyhow!("the {name} pane never showed an error beside its title"))?;
        let (title, shown) = (title.unwrap(), shown.unwrap());
        ensure!(title.0 + title.2 <= shown.0 + 1.0 && shown.2 > 20.0, "{name}: the error should sit right of the title: title {title:?} error {shown:?}");
        eprintln!("wheel-gpui: {name}: title {title:?}, error box {shown:?}");
        draw(window, Some(output.join(format!("client-plugin-{name}-header.png"))), cx)?;
        headers.push((name, title, shown));
    }
    // The header names the plugin pane by its title: "Sample · p25" is about 77 points wide whole, so a title under 70 is
    // squeezed, and the short and the long error leave the title one width.
    ensure!(headers.iter().all(|h| h.1 .2 >= 70.0 && h.1 .2 == headers[0].1 .2), "a title was squeezed by its error: {headers:?}");
    ensure!((headers[0].1 .2 - headers[1].1 .2).abs() < 6.0, "the title's width changed with the error: {:?} vs {:?}", headers[0].1, headers[1].1);
    report.insert("tall".into(), json!({"last_row": last, "content": content, "visible": visible, "offset": offset, "png_bytes": bytes}));
    // `wheel pane reload` runs a plugin pane's script again from the top: the counter's `init`
    // keeps its count across a hot reload, so only a fresh run reads `Count 0` after a press.
    let (ok, _, err) = run_pumped(&["pane", "kind", &pane, "plugin", "--plugin", "counter", "--plugin-pane", "counter"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane kind plugin counter: {err}");
    host_plugin(&mut connection, &mut layouts, window, &pane, "counter/counter", cx).await?;
    let mut seen = Value::Null;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        seen = state(cx)?;
        if texts(&seen).iter().any(|t| t == "Count 0") {
            break;
        }
    }
    ensure!(texts(&seen).iter().any(|t| t == "Count 0"), "the counter never drew: error {} texts {:?}", seen["error"], texts(&seen));
    let button = components(&seen).iter().find(|c| c["type"] == "Button").and_then(|c| c["id"].as_str().map(str::to_owned)).ok_or_else(|| anyhow::anyhow!("the counter has no button"))?;
    let pressed = op(json!({"action":"press","component":button}), cx)?;
    ensure!(pressed["ok"] == true, "the counter's button refused a press: {pressed}");
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        seen = state(cx)?;
        if texts(&seen).iter().any(|t| t == "Count 1") {
            break;
        }
    }
    ensure!(texts(&seen).iter().any(|t| t == "Count 1"), "a press did not count: {:?}", texts(&seen));
    let restarts_before = seen["restarts"].as_u64().unwrap_or(0);
    let (ok, _, err) = run_pumped(&["pane", "reload", &pane], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane reload on the counter: {err}");
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        seen = state(cx)?;
        if seen["restarts"].as_u64().unwrap_or(0) > restarts_before && texts(&seen).iter().any(|t| t == "Count 0") {
            break;
        }
    }
    ensure!(seen["restarts"].as_u64().unwrap_or(0) > restarts_before && texts(&seen).iter().any(|t| t == "Count 0") && seen["error"].is_null(),
        "the reload did not run the counter from the top: restarts {} texts {:?} error {}", seen["restarts"], texts(&seen), seen["error"]);
    report.insert("counter_reload".into(), json!({"restarts": seen["restarts"], "texts": texts(&seen)}));
    // The fixture's `dialogs` plugin keeps its Alert's and ConfirmationDialog's `presented`, its Table's selection and the row it opened in its state.
    let (ok, _, err) = run_pumped(&["pane", "kind", &pane, "plugin", "--plugin", "dialogs", "--plugin-pane", "dialogs"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane kind plugin dialogs: {err}");
    host_plugin(&mut connection, &mut layouts, window, &pane, "dialogs/dialogs", cx).await?;
    report.insert("dialogs".into(), dialogs_in_gpui(&mut connection, &mut layouts, window, &output, &pane, cx).await?);
    // The fixture's `embeds` plugin draws a Terminal and an AgentChat naming the panes its two fields hold.
    let (ok, _, err) = run_pumped(&["pane", "kind", &pane, "plugin", "--plugin", "embeds", "--plugin-pane", "embeds"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane kind plugin embeds: {err}");
    host_plugin(&mut connection, &mut layouts, window, &pane, "embeds/embeds", cx).await?;
    plugin_settled(&mut connection, &mut layouts, window, &pane, "embeds", cx).await?;
    draw(window, Some(output.join("client-plugin-embeds.png")), cx)?;
    report.insert("embeds".into(), json!({"gpui_embeds": embeds_in_gpui(&mut connection, &mut layouts, window, &output, &pane, cx).await?}));
    // Its `web` pane draws a WebView whose url and artifact its two fields hold, and a Map.
    let (ok, _, err) = run_pumped(&["pane", "kind", &pane, "plugin", "--plugin", "embeds", "--plugin-pane", "web"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane kind plugin embeds web: {err}");
    host_plugin(&mut connection, &mut layouts, window, &pane, "embeds/web", cx).await?;
    report.insert("web_embeds".into(), web_embeds_in_gpui(&mut connection, &mut layouts, window, &native, &output, &pane, cx).await?);
    // The gallery again, for its four VideoStreams playing in GPUI's own slots.
    let (ok, _, err) = run_pumped(&["pane", "kind", &pane, "plugin", "--plugin", "gallery", "--plugin-pane", "gallery"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "pane kind plugin gallery: {err}");
    host_plugin(&mut connection, &mut layouts, window, &pane, "gallery/gallery", cx).await?;
    report.insert("stream_embeds".into(), stream_embeds_in_gpui(&mut connection, &mut layouts, window, &native, &output, &pane, cx).await?);
    switch_session(window, first_session.as_deref().unwrap(), cx).await?;
    ensure!(shown(window, cx)? == (first_session.clone(), first_space.clone()), "clicking the first session after the plugin panes did not come back");
    wait(&native, "the first space's views shown after the plugin panes", |st| native_panes.iter().all(|(id, _)| st["panes"][id.as_str()]["hidden"] == false), cx).await?;
    Ok((Run { connection, layouts, window, native, markers, output }, json!({"pane": pane, "panes": report})))
}

/// One component of a plugin pane's tree as GPUI lists it: (id, type, text).
type PluginEntry = (String, String, String);

fn plugin_entries(s: &Value) -> Vec<PluginEntry> {
    s["components"].as_array().cloned().unwrap_or_default().iter()
        .map(|c| (c["id"].as_str().unwrap_or("").to_owned(), c["type"].as_str().unwrap_or("").to_owned(), c["text"].as_str().unwrap_or("").to_owned())).collect()
}

fn plugin_preview(window: ClientWindow, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    window.update(cx, |c, _, _| c.plugin_preview_json(pane))
}

/// The script state of GPUI's preview of `pane`, which `plugin_preview_json` carries as JSON text.
fn plugin_preview_state(window: ClientWindow, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    Ok(serde_json::from_str(plugin_preview(window, pane, cx)?["state"].as_str().unwrap_or("null")).unwrap_or(Value::Null))
}

/// Where GPUI drew previewed plugin pane `pane`'s page in the last frame (window points).
fn plugin_body(window: ClientWindow, pane: &str, cx: &mut AsyncApp) -> Result<(f32, f32, f32, f32)> {
    window.update(cx, |c, _, _| c.control_bounds(pane, "body"))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no page for plugin pane {pane}"))
}

/// The pane host's `plugin` op on plugin pane `pane` as GPUI runs it (`Client::plugin_op`): `args`
/// holds `action` and what it reads.
fn plugin_op(window: ClientWindow, pane: &str, args: Value, cx: &mut AsyncApp) -> Result<Value> {
    window.update(cx, |c, _, cx| c.plugin_op(pane, &args, cx))
}

/// Waits until GPUI runs `entry` (`<plugin>/<pane>`) in plugin pane `pane`, the script `wheel pane
/// kind` just set: the pane's own layout change starts it.
async fn host_plugin(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, pane: &str, entry: &str, cx: &mut AsyncApp) -> Result<()> {
    for _ in 0..100 {
        draw(window, None, cx)?;
        if plugin_preview(window, pane, cx)?["runs"] == entry {
            return Ok(());
        }
        pump(connection, 100, layouts, window, cx).await?;
    }
    anyhow::bail!("pane {pane} never ran plugin pane {entry} in GPUI: {}", plugin_preview(window, pane, cx)?["runs"])
}

/// Whether the tree `entries` of plugin pane `what` shows its content rather than a loading line:
/// the gallery its last class's heading, dialogs its Show alert, the embeds panes their AgentChat or
/// Map and kennel this folder's profile.
fn plugin_drawn(what: &str, entries: &[PluginEntry]) -> bool {
    let text = |want: &dyn Fn(&str) -> bool| entries.iter().any(|(_, _, t)| want(t));
    let kind = |k: &str| entries.iter().any(|(_, t, _)| t == k);
    let shown = match what {
        "kennel" => text(&|t| t.contains("profile: fixture")),
        "gallery" | "gallery streams" => text(&|t| t == "Wheel's own component"),
        "dialogs" => text(&|t| t == "Show alert"),
        "embeds" => kind("AgentChat"),
        "embeds web" => kind("Map"),
        _ => true,
    };
    shown && !entries.is_empty() && !text(&|t| t.starts_with("Reading"))
}

/// Waits until GPUI's plugin pane `pane` (`what` in messages) draws its content ([`plugin_drawn`])
/// with no script error, the same nodes two reads running (their texts may move, as the stream
/// demo's do with its frames) and no component the client lacks.
async fn plugin_settled(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, pane: &str, what: &str, cx: &mut AsyncApp) -> Result<Vec<PluginEntry>> {
    let (mut ours, mut last, mut p) = (vec![], None, Value::Null);
    for _ in 0..200 {
        pump(connection, 100, layouts, window, cx).await?;
        draw(window, None, cx)?;
        p = plugin_preview(window, pane, cx)?;
        ours = plugin_entries(&p);
        let nodes: Vec<(String, String)> = ours.iter().map(|(id, kind, _)| (id.clone(), kind.clone())).collect();
        if p["error"].is_null() && plugin_drawn(what, &ours) && last.as_ref() == Some(&nodes) {
            // A name the client does not list draws nothing; Unsupported and AudioPlayer draw its placeholder.
            // A TableRow is the view tree's node for one row of a Table, which draws it. The gallery's `Nope` shows the unknown mark.
            let missing: Vec<&PluginEntry> = ours.iter().filter(|(_, t, _)| matches!(t.as_str(), "Unsupported" | "AudioPlayer") || (!matches!(t.as_str(), "TableRow" | "Nope") && !PLUGIN_COMPONENTS.contains(&t.as_str()))).collect();
            ensure!(missing.is_empty(), "GPUI's {what} asked for components the client lacks: {missing:?}");
            return Ok(ours);
        }
        last = Some(nodes);
    }
    let texts: Vec<&str> = ours.iter().map(|(_, _, t)| t.as_str()).filter(|t| !t.is_empty()).take(8).collect();
    anyhow::bail!("GPUI's {what} never drew its content: {} components, texts {texts:?}; error {}", ours.len(), p["error"])
}

/// The window's picture cut to `rect` (window points), clipped to `body`, saved to `path`.
fn cut_picture(window: ClientWindow, body: (f32, f32, f32, f32), rect: (f32, f32, f32, f32), path: &std::path::Path, cx: &mut AsyncApp) -> Result<()> {
    let any: gpui::AnyWindowHandle = window.into();
    any.update(cx, |_, w, cx| -> Result<()> {
        w.draw(cx).clear();
        let image = w.render_to_image()?;
        let scale = image.width() as f32 / f32::from(w.viewport_size().width);
        let (x0, y0) = (rect.0.max(body.0), rect.1.max(body.1));
        let (x1, y1) = ((rect.0 + rect.2).min(body.0 + body.2), (rect.1 + rect.3).min(body.1 + body.3));
        ensure!(x1 > x0 && y1 > y0, "{rect:?} lies outside the body {body:?}");
        let [x, y] = [x0, y0].map(|v| ((v * scale) as u32).min(image.width() - 1));
        let (cw, ch) = ((((x1 - x0) * scale) as u32).min(image.width() - x), (((y1 - y0) * scale) as u32).min(image.height() - y));
        image::imageops::crop_imm(&image, x, y, cw, ch).to_image().save(path)?;
        Ok(())
    })?
}

/// A press and release of `button` at `at` through the window's own dispatch, as the person
/// clicks GPUI's view; the frame between the move and the press places the hover there.
fn gpui_click(window: gpui::AnyWindowHandle, at: gpui::Point<gpui::Pixels>, button: gpui::MouseButton, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |_, w, cx| {
        w.dispatch_event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at, pressed_button: None, modifiers: Default::default() }), cx);
        w.draw(cx).clear();
        w.dispatch_event(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: at, modifiers: Default::default(), click_count: 1, first_mouse: false }), cx);
        w.dispatch_event(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position: at, modifiers: Default::default(), click_count: 1 }), cx);
    })?;
    Ok(())
}

/// Clicks the middle of control `id` that previewed plugin pane `pane` recorded in a fresh frame, then draws the result.
fn press_recorded(window: ClientWindow, pane: &str, id: &str, cx: &mut AsyncApp) -> Result<()> {
    draw(window, None, cx)?;
    let r = window.update(cx, |c, _, _| c.control_bounds(pane, id))?.ok_or_else(|| anyhow::anyhow!("plugin pane {pane} drew no {id} to press"))?;
    gpui_click(window.into(), gpui::point(gpui::px(r.0 + r.2 / 2.), gpui::px(r.1 + r.3 / 2.)), gpui::MouseButton::Left, cx)?;
    draw(window, None, cx)
}


/// GPUI's page of plugin pane `pane`, which shows plugin pane `name` and has settled, cut to
/// `gpui-plugin-<name>.png`.
fn plugin_picture(window: ClientWindow, output: &std::path::Path, pane: &str, name: &str, cx: &mut AsyncApp) -> Result<Value> {
    let body = plugin_body(window, pane, cx)?;
    let png = output.join(format!("gpui-plugin-{name}.png"));
    cut_picture(window, body, body, &png, cx)?;
    let bytes = std::fs::metadata(&png).map(|m| m.len()).unwrap_or(0);
    ensure!(bytes > 0, "GPUI's picture of the {name} plugin pane is empty: {}", png.display());
    Ok(json!({"picture": png, "picture_bytes": bytes}))
}

/// Sends one pointer event to the window through GPUI, as `gpui_click` does.
fn gpui_input(window: gpui::AnyWindowHandle, e: gpui::PlatformInput, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |_, w, cx| {
        w.dispatch_event(e, cx);
    })?;
    Ok(())
}

fn mouse(kind: &str, at: gpui::Point<gpui::Pixels>, pressed: bool) -> gpui::PlatformInput {
    let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::default());
    match kind {
        "down" => gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: at, modifiers, click_count: 1, first_mouse: false }),
        "up" => gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position: at, modifiers, click_count: 1 }),
        _ => gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at, pressed_button: pressed.then_some(button), modifiers }),
    }
}

/// GPUI's own Canvas (wheel-4d1o.4), on a fresh preview of the gallery plugin pane `pane`, through
/// real GPUI pointer events. The `ops` scene: every label's drawn width equals its `measureText`
/// width, moving over a hit hovers it, a scroll zooms the camera and Fit fits it again. The drawn
/// Canvas (`ui.Canvas` with `on_pointer`): the script gets the size GPUI drew it at, moving over
/// its box hovers it, a click opens it, a drag of (40, 25) pans by (40, 25).
#[allow(clippy::too_many_arguments)]
async fn canvas_in_gpui(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, output: &std::path::Path, pane: &str, name: &str, cx: &mut AsyncApp) -> Result<Value> {
    ensure!(window.update(cx, |c, _, _| c.preview_plugin(pane))?, "preview_plugin found no plugin pane {pane} for {name}");
    let steps = async {
        plugin_settled(connection, layouts, window, pane, name, cx).await?;
        // The Canvas, once its script has drawn it at the size GPUI reported.
        let (mut id, mut seen) = (String::new(), Value::Null);
        let began = std::time::Instant::now();
        for _ in 0..200 {
            draw(window, None, cx)?;
            pump(connection, 100, layouts, window, cx).await?;
            draw(window, None, cx)?;
            seen = plugin_preview(window, pane, cx)?;
            // The gallery's scene Canvas is the one with hits; scrolled into the pane so the pointer can reach it.
            let canvases: Vec<String> = seen["components"].as_array().into_iter().flatten().filter(|c| c["type"] == "Canvas").filter_map(|c| c["id"].as_str().map(str::to_owned)).collect();
            id = canvases.iter().find(|i| seen["canvases"][i.as_str()]["hits"].as_array().is_some_and(|h| !h.is_empty())).cloned().unwrap_or_else(|| canvases.first().cloned().unwrap_or_default());
            if name == "gallery" && !id.is_empty() {
                let body = plugin_body(window, pane, cx)?;
                if let Some(at) = window.update(cx, |c, _, _| c.control_bounds(pane, &id))? && (at.1 < body.1 || at.1 + at.3 > body.1 + body.3) {
                    window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, 0., cx))?;
                    draw(window, None, cx)?;
                    let top = window.update(cx, |c, _, _| c.control_bounds(pane, &id))?.map_or(0., |r| r.1 - body.1 - 40.);
                    window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, top, cx))?;
                }
            }
            let c = &seen["canvases"][&id];
            let ready = c["hits"].as_array().is_some_and(|h| !h.is_empty());
            if !id.is_empty() && ready && !c["texts"].as_array().is_none_or(Vec::is_empty) {
                break;
            }
        }
        ensure!(!id.is_empty() && seen["error"].is_null(), "GPUI's {name} drew no Canvas: error {} canvases {} view {} pending {} feeds {} types {:?}", seen["error"], seen["canvases"],
            plugin_preview_state(window, pane, cx)?["view"], seen["pending_feeds"], seen["feeds"], seen["components"].as_array().into_iter().flatten().map(|c| c["type"].clone()).collect::<Vec<_>>());
        draw(window, None, cx)?;
        let bounds = window.update(cx, |c, _, _| c.control_bounds(pane, &id))?.ok_or_else(|| anyhow::anyhow!("GPUI recorded no bounds for {name}'s Canvas {id}"))?;
        ensure!(bounds.2 > 0. && bounds.3 > 0., "GPUI drew {name}'s Canvas {id} at {}x{}: it should take the width it is offered", bounds.2, bounds.3);
        let canvas = seen["canvases"][&id].clone();
        // measureText of every label against the width GPUI drew it at.
        let texts = canvas["texts"].as_array().cloned().unwrap_or_default();
        ensure!(!texts.is_empty(), "GPUI's {name} Canvas drew no label: {canvas}");
        let bounds = window.update(cx, |c, _, _| c.control_bounds(pane, &id))?.unwrap_or(bounds);
        let worst = texts.iter().map(|t| (t["drawn"].as_f64().unwrap_or(0.) - t["measured"].as_f64().unwrap_or(0.)).abs()).fold(0., f64::max);
        ensure!(worst <= 0.5, "a label on {name}'s Canvas draws wider or narrower than measureText says (worst {worst:.2} pt): {texts:?}");
        let at = |x: f64, y: f64| gpui::point(gpui::px(bounds.0 + x as f32), gpui::px(bounds.1 + y as f32));
        let hover_png = output.join(format!("gpui-plugin-{name}-canvas.png"));
        let mut out = json!({"canvas_ms": began.elapsed().as_millis() as u64, "canvas": id, "bounds": [bounds.0, bounds.1, bounds.2, bounds.3], "labels": texts.len(), "worst_label_pt": worst, "picture": hover_png});
        {
            let hit = canvas["hits"][0].clone();
            let r: Vec<f64> = hit["rect"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
            ensure!(r.len() == 4, "{name}'s scene drew no hit in view: {canvas}");
            let (cx0, cy0) = (r[0] + r[2] / 2., r[1] + r[3] / 2.);
            gpui_input(window.into(), mouse("move", at(cx0, cy0), false), cx)?;
            draw(window, None, cx)?;
            let hovered = plugin_preview(window, pane, cx)?["canvases"][&id]["hover"].clone();
            ensure!(hovered.is_array(), "moving over hit {} should hover the scene: {hovered}", hit["id"]);
            let body = plugin_body(window, pane, cx)?;
            cut_picture(window, body, body, &hover_png, cx)?;
            draw(window, None, cx)?;
            let cam = |cx: &mut AsyncApp| -> Result<Value> { Ok(plugin_preview(window, pane, cx)?["canvases"][&id]["camera"].clone()) };
            let s0 = cam(cx)?;
            let mid = at(f64::from(bounds.2) / 2., f64::from(bounds.3) / 2.);
            gpui_input(window.into(), mouse("move", mid, false), cx)?;
            draw(window, None, cx)?;
            gpui_input(window.into(), gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent { position: mid, delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(120.))), modifiers: Default::default(), touch_phase: gpui::TouchPhase::Moved }), cx)?;
            draw(window, None, cx)?;
            let zoomed = cam(cx)?;
            ensure!(zoomed["auto"] == false && zoomed["s"] != s0["s"], "a scroll over the scene should zoom its camera: before {s0} after {zoomed}");
            let fit = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{id}#fit")))?.ok_or_else(|| anyhow::anyhow!("{name}'s scene drew no Fit control"))?;
            gpui_click(window.into(), gpui::point(gpui::px(fit.0 + fit.2 / 2.), gpui::px(fit.1 + fit.3 / 2.)), gpui::MouseButton::Left, cx)?;
            draw(window, None, cx)?;
            let fitted = cam(cx)?;
            ensure!(fitted["auto"] == true, "Fit should fit the scene again: {fitted}");
            out["scene"] = json!({"hit": hit["id"], "zoom": [s0["s"], zoomed["s"]], "fit": fitted["auto"]});
        }
        // The gallery's drawn Canvas (`ui.Canvas` with `on_pointer`): the script draws at the size GPUI
        // reports, and GPUI's real pointer events reach it as pointerAction: a move over the box hovers it,
        // a click opens it, and a drag on empty space pans the drawing by the distance dragged.
        let canvases = plugin_preview(window, pane, cx)?["canvases"].clone();
        let pid = canvases.as_object().and_then(|m| m.iter().find(|(_, c)| c["texts"].as_array().is_some_and(|t| t.iter().any(|t| t["text"].as_str().is_some_and(|x| x.starts_with("box"))))))
            .map(|(k, _)| k.clone()).ok_or_else(|| anyhow::anyhow!("the gallery drew no pointer Canvas (a Canvas labelled `box`): {canvases}"))?;
        let body = plugin_body(window, pane, cx)?;
        if let Some(r) = window.update(cx, |c, _, _| c.control_bounds(pane, &pid))? && (r.1 < body.1 || r.1 + r.3 > body.1 + body.3) {
            window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, 0., cx))?;
            draw(window, None, cx)?;
            let top = window.update(cx, |c, _, _| c.control_bounds(pane, &pid))?.map_or(0., |r| r.1 - body.1 - 40.);
            window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, top, cx))?;
        }
        let mut pb = (0., 0., 0., 0.);
        let mut reported = Value::Null;
        for _ in 0..50 {
            draw(window, None, cx)?;
            pump(connection, 50, layouts, window, cx).await?;
            pb = window.update(cx, |c, _, _| c.control_bounds(pane, &pid))?.ok_or_else(|| anyhow::anyhow!("GPUI recorded no bounds for the gallery's pointer Canvas {pid}"))?;
            reported = plugin_preview(window, pane, cx)?["canvases"][&pid]["reported"].clone();
            if reported == json!([pb.2, pb.3]) {
                break;
            }
        }
        ensure!(reported == json!([pb.2, pb.3]), "the gallery's pointer Canvas reported {reported} but GPUI drew it {}x{}", pb.2, pb.3);
        let pat = |x: f64, y: f64| gpui::point(gpui::px(pb.0 + x as f32), gpui::px(pb.1 + y as f32));
        macro_rules! until {
            ($what:expr, $ok:expr) => {{
                let mut now = Value::Null;
                for _ in 0..50 {
                    draw(window, None, cx)?;
                    pump(connection, 50, layouts, window, cx).await?;
                    now = plugin_preview_state(window, pane, cx)?["canvas"].clone();
                    if $ok(&now) {
                        break;
                    }
                }
                ensure!($ok(&now), "the gallery's pointer Canvas: {}: {now}", $what);
                now
            }};
        }
        let st = plugin_preview_state(window, pane, cx)?["canvas"].clone();
        let (bx, by) = (st["layout"]["box"]["x"].as_f64().unwrap_or(0.), st["layout"]["box"]["y"].as_f64().unwrap_or(0.));
        let (hx, hy) = (bx + 20., by + 15.);
        gpui_input(window.into(), mouse("move", pat(hx, hy), false), cx)?;
        until!("moving over the box should hover it", |s: &Value| s["hover"] == "box");
        let pointer_png = output.join(format!("gpui-plugin-{name}-pointer.png"));
        cut_picture(window, body, body, &pointer_png, cx)?;
        gpui_input(window.into(), mouse("down", pat(hx, hy), false), cx)?;
        gpui_input(window.into(), mouse("up", pat(hx, hy), false), cx)?;
        until!("a click on the box should open it", |s: &Value| s["open"] == "box");
        // The drawing follows the state: the opened box draws its label as `box (open)`.
        let opened = |t: &Value| t.as_array().is_some_and(|t| t.iter().any(|t| t["text"] == "box (open)"));
        let mut drawn = Value::Null;
        for _ in 0..50 {
            draw(window, None, cx)?;
            pump(connection, 50, layouts, window, cx).await?;
            drawn = plugin_preview(window, pane, cx)?["canvases"][&pid]["texts"].clone();
            if opened(&drawn) {
                break;
            }
        }
        ensure!(opened(&drawn), "the gallery's pointer Canvas opened the box but drew {drawn}");
        let (px, py) = (f64::from(pb.2) - 60., f64::from(pb.3) - 40.);
        gpui_input(window.into(), mouse("move", pat(px, py), false), cx)?;
        draw(window, None, cx)?;
        gpui_input(window.into(), mouse("down", pat(px, py), false), cx)?;
        gpui_input(window.into(), mouse("move", pat(px + 40., py + 25.), true), cx)?;
        gpui_input(window.into(), mouse("up", pat(px + 40., py + 25.), false), cx)?;
        until!("a drag of (40, 25) should pan by (40, 25)", |s: &Value| s["ox"].as_f64() == Some(40.) && s["oy"].as_f64() == Some(25.) && s["press"].is_null());
        // A scroll over the stage is `wheel`: it pans by its deltas.
        let over = pat(px + 40., py + 25.);
        gpui_input(window.into(), gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent { position: over, delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(-10.), gpui::px(-5.))), modifiers: Default::default(), touch_phase: gpui::TouchPhase::Moved }), cx)?;
        until!("a scroll of (-10, -5) should pan to (30, 20)", |s: &Value| s["ox"].as_f64() == Some(30.) && s["oy"].as_f64() == Some(20.));
        // A pinch of +0.5 then +0.2 over the stage is `magnify`: the scale since it began ends at 1.7, and it began once.
        for (delta, phase) in [(0.5f32, gpui::TouchPhase::Started), (0.2, gpui::TouchPhase::Moved), (0., gpui::TouchPhase::Ended)] {
            gpui_input(window.into(), gpui::PlatformInput::Pinch(gpui::PinchEvent { position: over, delta, modifiers: Default::default(), phase }), cx)?;
        }
        let near = |v: &Value, want: f64| v.as_f64().is_some_and(|v| (v - want).abs() < 1e-4);
        let panned = until!("a pinch of +0.5 then +0.2 should scale the box to 1.7 from a base of 1", |s: &Value| near(&s["scale"], 1.7) && near(&s["base"], 1.));
        out["pointer"] = json!({"canvas": pid, "open": panned["open"], "pan": [panned["ox"], panned["oy"]], "scale": panned["scale"], "reported": reported, "picture": pointer_png});
        eprintln!("wheel-gpui: {name}'s Canvas in GPUI: {out}");
        Ok::<Value, anyhow::Error>(out)
    }.await;
    window.update(cx, |c, _, _| c.end_plugin(pane))?;
    draw(window, None, cx)?;
    steps
}

/// One character typed through GPUI's key dispatch, with the text it types.
fn typed(c: char) -> gpui::Keystroke {
    gpui::Keystroke { modifiers: Default::default(), key: if c == ' ' { "space".into() } else { c.to_lowercase().to_string() }, key_char: Some(c.to_string()) }
}

/// GPUI's own Terminal and AgentChat embeds (wheel-4d1o.5) on a fresh preview of the fixture's
/// `embeds` plugin pane `pane`, against real panes: a terminal pane made in the Plugins space's
/// background (so only the embed draws it) and the fixture's agent pane, named through the page's
/// two fields. Case 1: both resolve, attach and draw at a size that is not zero; a GPUI click on
/// the terminal gives it the keyboard, `echo embed-ok` typed through GPUI's key dispatch reaches
/// the term, and the grid sent is the embed's. Case 2: a message typed into the AgentChat's
/// composer and sent with Return raises a request whose card the embed draws, and a GPUI click on
/// its Allow answers it. The notes: no pane named, a pane with no terminal, a pane holding no
/// agent, the terminal pane emptied and closed. Case 4: the pane made a terminal again under its
/// id attaches its new term.
#[allow(clippy::too_many_arguments)]
async fn embeds_in_gpui(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, output: &std::path::Path, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    let agent_pane = std::env::var("WHEEL_CLIENT_AGENT_PANE")?;
    let (ok, out, err) = run_pumped(&["pane", "split", pane, "--background"], connection, layouts, window, cx).await?;
    ensure!(ok, "wheel pane split {pane} --background failed: {err}");
    let term_pane = out.lines().last().unwrap_or_default().trim().to_owned();
    let (ok, _, err) = run_pumped(&["pane", "kind", &term_pane, "terminal"], connection, layouts, window, cx).await?;
    ensure!(ok, "wheel pane kind {term_pane} terminal failed: {err}");
    ensure!(window.update(cx, |c, _, _| c.preview_plugin(pane))?, "preview_plugin found no plugin pane {pane} for embeds");
    let steps = async {
        let began = std::time::Instant::now();
        plugin_settled(connection, layouts, window, pane, "embeds", cx).await?;
        let comps = plugin_preview(window, pane, cx)?["components"].clone();
        let field = |label: &str| comps.as_array().into_iter().flatten().find(|c| c["type"] == "TextField" && c["label"] == label)
            .and_then(|c| c["id"].as_str().map(str::to_owned)).ok_or_else(|| anyhow::anyhow!("the embeds pane has no {label} field: {comps}"));
        let (term_field, agent_field) = (field("Terminal pane")?, field("Agent pane")?);
        // An embed's entry in the preview's `embeds`, by its component.
        let embed = |e: &Value, component: &str| e.as_object().into_iter().flatten().find(|(_, v)| v["component"] == component).map(|(_, v)| v.clone()).unwrap_or(Value::Null);
        let rect = |v: &Value, k: &str| -> Vec<f32> { v[k].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|f| f as f32).collect() };
        let sized = |v: &Value| { let r = rect(v, "bounds"); r.len() == 4 && r[2] > 0. && r[3] > 0. };
        let set = |id: &str, value: &str, cx: &mut AsyncApp| -> Result<()> {
            ensure!(window.update(cx, |c, _, cx| { let ok = c.plugin_set(pane, id, json!(value), cx); cx.notify(); ok })?, "the embeds pane has no field {id}");
            Ok(())
        };
        macro_rules! until {
            ($what:expr, $ok:expr) => {{
                let mut now = Value::Null;
                for _ in 0..150 {
                    draw(window, None, cx)?;
                    pump(connection, 100, layouts, window, cx).await?;
                    draw(window, None, cx)?;
                    now = plugin_preview(window, pane, cx)?["embeds"].clone();
                    if $ok(&now) {
                        break;
                    }
                }
                ensure!($ok(&now), "GPUI's embeds: {}: {now}", $what);
                now
            }};
        }
        until!("both embeds should say they name no pane", |e: &Value| embed(e, "Terminal")["note"] == "Terminal names no pane" && embed(e, "AgentChat")["note"] == "AgentChat names no pane");
        let unnamed = output.join("gpui-plugin-embeds-unnamed.png");
        let body = plugin_body(window, pane, cx)?;
        cut_picture(window, body, body, &unnamed, cx)?;
        // Case 1: the terminal and the agent, attached and drawn.
        set(&term_field, &term_pane, cx)?;
        set(&agent_field, &agent_pane, cx)?;
        let drawn = until!("both embeds should attach and draw at a size that is not zero", |e: &Value| {
            let (t, a) = (embed(e, "Terminal"), embed(e, "AgentChat"));
            t["attached"] == true && sized(&t) && t["grid"][0].as_u64().unwrap_or(0) > 0 && t["grid"][1].as_u64().unwrap_or(0) > 0 && a["attached"] == true && sized(&a) && a["draws"].as_u64().unwrap_or(0) > 0
        });
        let (t, a) = (embed(&drawn, "Terminal"), embed(&drawn, "AgentChat"));
        let (tb, ab) = (rect(&t, "bounds"), rect(&a, "bounds"));
        ensure!((tb[3] - 160.).abs() < 0.5 && (ab[3] - 360.).abs() < 0.5, "the embeds drew {}x{} and {}x{}, not 160 and 360 tall", tb[2], tb[3], ab[2], ab[3]);
        // Side by side in a Row, each takes half the width the row is offered.
        ensure!((tb[2] - ab[2]).abs() < 1. && tb[2] > body.2 / 3., "the embeds should share the page's width ({}) evenly: {} and {}", body.2, tb[2], ab[2]);
        ensure!(rect(&t, "body").iter().zip(&tb).all(|(a, b)| (a - b).abs() < 0.5), "the terminal's body {:?} should be the embed's rect {tb:?}", rect(&t, "body"));
        let agent = a["agent"].as_str().unwrap_or_default().to_owned();
        let composer = window.update(cx, |c, _, _| c.control_bounds(&agent, "draft"))?.ok_or_else(|| anyhow::anyhow!("the AgentChat embed drew no composer for {agent}"))?;
        ensure!(composer.1 >= ab[1] && composer.1 + composer.3 <= ab[1] + ab[3] + 0.5, "the composer {composer:?} lies outside the AgentChat embed {ab:?}");
        let png = output.join("gpui-plugin-embeds.png");
        cut_picture(window, body, body, &png, cx)?;
        // A click gives the terminal the keyboard, and keys typed through GPUI reach its term.
        gpui_click(window.into(), gpui::point(gpui::px(tb[0] + tb[2] / 2.), gpui::px(tb[1] + tb[3] / 2.)), gpui::MouseButton::Left, cx)?;
        until!("a click on the Terminal embed should give it the keyboard", |e: &Value| embed(e, "Terminal")["focused"] == true);
        let keys: Vec<gpui::Keystroke> = "echo embed-ok".chars().map(typed).chain([chord("enter")]).collect();
        press(window, &keys, cx)?;
        let typed_in = until!("`echo embed-ok` typed through GPUI should reach the term", |e: &Value| embed(e, "Terminal")["viewport"].as_str().is_some_and(|v| v.matches("embed-ok").count() >= 2));
        let t = embed(&typed_in, "Terminal");
        // Output nothing in the window asked for: only its arrival can redraw the page holding the embed.
        let term = t["term"].as_str().unwrap_or_default();
        let (ok, _, err) = run_pumped(&["term", "send", term, "clear;echo embed-outside", "--enter"], connection, layouts, window, cx).await?;
        ensure!(ok, "wheel term send {term} failed: {err}");
        until!("output nothing in the window asked for should redraw the embed", |e: &Value| embed(e, "Terminal")["viewport"].as_str().is_some_and(|v| v.lines().any(|l| l == "embed-outside")));
        // The grid sent is the one the embed's size gives once it holds the keyboard.
        let sent = until!("the grid sent should be the embed's grid", |e: &Value| { let t = embed(e, "Terminal"); !t["sent"].is_null() && t["sent"] == t["grid"] });
        let grid = embed(&sent, "Terminal")["grid"].clone();
        // Case 2: the agent's conversation and composer, live in the page.
        let replies = |cx: &mut AsyncApp| -> Result<String> { Ok(window.update(cx, |c, _, _| c.transcripts.get(&agent).map(|t| t.rows.iter().filter_map(|r| match &r.kind { Kind::Reply(x) => Some(x.clone()), _ => None }).collect::<Vec<_>>().join("\n")).unwrap_or_default())?) };
        let mut ready = false;
        for _ in 0..300 {
            pump(connection, 100, layouts, window, cx).await?;
            ready = window.update(cx, |c, _, _| c.transcripts.get(&agent).is_some_and(|t| t.state == "ready"))?;
            if ready {
                break;
            }
        }
        ensure!(ready, "the embedded agent {agent} never read ready");
        let before = replies(cx)?.matches("permission: allow").count();
        gpui_click(window.into(), gpui::point(gpui::px(composer.0 + composer.2 / 2.), gpui::px(composer.1 + composer.3 / 2.)), gpui::MouseButton::Left, cx)?;
        until!("a click on the AgentChat's composer should give it the keyboard", |e: &Value| embed(e, "AgentChat")["focused"] == true);
        let text = "permission described";
        press(window, &text.chars().map(typed).collect::<Vec<_>>(), cx)?;
        let draft = window.update(cx, |c, _, _| c.draft(&agent))?;
        ensure!(draft == text, "typing into the AgentChat's composer left the draft {draft:?}");
        press(window, &[chord("enter")], cx)?;
        let (mut allow, mut perm) = (None, Value::Null);
        for _ in 0..300 {
            pump(connection, 100, layouts, window, cx).await?;
            draw(window, None, cx)?;
            perm = window.update(cx, |c, _, _| c.perm_card_json(&agent_pane))?;
            let id = perm["buttons"].as_array().and_then(|b| b.iter().find(|b| b["prominent"] == true)).and_then(|b| b["id"].as_str()).unwrap_or_default().to_owned();
            allow = window.update(cx, |c, _, _| c.control_bounds(&agent, &format!("perm:{id}")))?.filter(|b| b.1 >= ab[1] && b.1 < ab[1] + ab[3]);
            if allow.is_some() {
                break;
            }
        }
        let allow = allow.ok_or_else(|| anyhow::anyhow!("the message sent from the embed raised no card inside it: request {perm}"))?;
        let waiting = output.join("gpui-plugin-embeds-waiting.png");
        cut_picture(window, body, body, &waiting, cx)?;
        gpui_click(window.into(), gpui::point(gpui::px(allow.0 + allow.2 / 2.), gpui::px(allow.1 + allow.3 / 2.)), gpui::MouseButton::Left, cx)?;
        let mut answered = false;
        for _ in 0..300 {
            pump(connection, 100, layouts, window, cx).await?;
            draw(window, None, cx)?;
            let gone = window.update(cx, |c, _, _| !c.perms.iter().any(|p| p.agent == agent))?;
            if gone && replies(cx)?.matches("permission: allow").count() > before {
                answered = true;
                break;
            }
        }
        ensure!(answered, "Allow on the embed's card left the request: {}", window.update(cx, |c, _, _| c.perm_card_json(&agent_pane))?);
        // The notes: a pane with no terminal and a pane holding no agent.
        set(&term_field, &agent_pane, cx)?;
        set(&agent_field, &term_pane, cx)?;
        until!("the embeds should name what their panes lack", |e: &Value| embed(e, "Terminal")["note"] == format!("Pane {agent_pane} has no terminal").as_str() && embed(e, "AgentChat")["note"] == format!("Pane {term_pane} holds no agent").as_str());
        let notes = output.join("gpui-plugin-embeds-notes.png");
        cut_picture(window, body, body, &notes, cx)?;
        set(&term_field, &term_pane, cx)?;
        let back = until!("the Terminal embed should attach again", |e: &Value| embed(e, "Terminal")["attached"] == true);
        let first_term = embed(&back, "Terminal")["term"].as_str().unwrap_or_default().to_owned();
        // Case 4: the pane emptied is gone from the targets; made a terminal again it attaches its new term.
        let (ok, _, err) = run_pumped(&["pane", "kind", &term_pane, "empty"], connection, layouts, window, cx).await?;
        ensure!(ok, "wheel pane kind {term_pane} empty failed: {err}");
        until!("the emptied pane should read gone", |e: &Value| embed(e, "Terminal")["note"] == format!("Pane {term_pane} is gone").as_str());
        let detached = window.update(cx, |c, _, _| !c.terms.models.contains_key(&first_term))?;
        ensure!(detached, "the emptied pane's term {first_term} stayed attached");
        let (ok, _, err) = run_pumped(&["pane", "kind", &term_pane, "terminal"], connection, layouts, window, cx).await?;
        ensure!(ok, "wheel pane kind {term_pane} terminal again failed: {err}");
        let again = until!("the pane made a terminal again should attach its new term", |e: &Value| { let t = embed(e, "Terminal"); t["attached"] == true && t["term"].as_str().is_some_and(|s| s != first_term) && sized(&t) });
        let second_term = embed(&again, "Terminal")["term"].as_str().unwrap_or_default().to_owned();
        let (ok, _, err) = run_pumped(&["pane", "close", &term_pane], connection, layouts, window, cx).await?;
        ensure!(ok, "wheel pane close {term_pane} failed: {err}");
        until!("the closed pane should read gone", |e: &Value| embed(e, "Terminal")["note"] == format!("Pane {term_pane} is gone").as_str());
        let detached = window.update(cx, |c, _, _| !c.terms.models.contains_key(&second_term))?;
        ensure!(detached, "the closed pane's term {second_term} stayed attached");
        let out = json!({"embeds_ms": began.elapsed().as_millis() as u64, "terminal": {"pane": term_pane, "bounds": tb, "grid": grid, "viewport_has": "embed-ok", "terms": [first_term, second_term], "focused": t["focused"]},
            "agent": {"pane": agent_pane, "agent": agent, "bounds": ab, "answered": answered}, "pictures": [unnamed, png, waiting, notes]});
        eprintln!("wheel-gpui: embeds in GPUI: {out}");
        Ok::<Value, anyhow::Error>(out)
    }.await;
    window.update(cx, |c, _, _| c.end_plugin(pane))?;
    draw(window, None, cx)?;
    if steps.is_err() {
        let _ = run_pumped(&["pane", "close", &term_pane], connection, layouts, window, cx).await;
    }
    steps
}

/// An http server on a loopback port the check's WebView embed loads: every request gets one page
/// titled `title`. Its thread ends with the check.
fn serve_page(title: &'static str) -> Result<String> {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://127.0.0.1:{}/embedded.html", listener.local_addr()?.port());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let body = format!("<!doctype html><html><meta charset=\"utf-8\"><title>{title}</title><body style=\"background:#f4efe6;font:20px system-ui;padding:20px\"><h1>{title}</h1></body></html>");
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    Ok(url)
}

/// GPUI's own WebView and Map embeds (wheel-4d1o.5) on a fresh preview of the fixture's `embeds/web`
/// plugin pane `pane`, each in a native slot of its own. The Map: its slot lies on the rect the
/// embed drew at, not zero by either measure, and looks at the region the page names with both its
/// pins. A non-http url and a url beside an artifact show their notes and no slot. A WebView on a
/// loopback page the check serves: its slot lies on the embed's rect and the page loads; the
/// picture of the page with both native views drawn in goes beside `wheel pane shot`'s. Scrolled
/// partly out of the page, the slot is cut at the page's top; scrolled out, it hides. A WebView on
/// the fixture's `embedded` artifact opens wheeld's page for it in the artifact's own store; a name
/// with no artifact shows wheeld's refusal. Ending the preview closes both slots.
#[allow(clippy::too_many_arguments)]
async fn web_embeds_in_gpui(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, native: &Native, output: &std::path::Path, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    let served = serve_page("Embedded page")?;
    ensure!(window.update(cx, |c, _, _| c.preview_plugin(pane))?, "preview_plugin found no plugin pane {pane} for the web embeds");
    let mut keys = vec![];
    let steps = async {
        let began = std::time::Instant::now();
        plugin_settled(connection, layouts, window, pane, "embeds web", cx).await?;
        let preview = plugin_preview(window, pane, cx)?;
        let comps = preview["components"].clone();
        let cwd = preview["cwd"].as_str().unwrap_or_default().to_owned();
        let field = |label: &str| comps.as_array().into_iter().flatten().find(|c| c["type"] == "TextField" && c["label"] == label)
            .and_then(|c| c["id"].as_str().map(str::to_owned)).ok_or_else(|| anyhow::anyhow!("the web embeds pane has no {label} field: {comps}"));
        let (url_field, artifact_field) = (field("Web url")?, field("Web artifact")?);
        let embed = |e: &Value, component: &str| e.as_object().into_iter().flatten().find(|(_, v)| v["component"] == component).map(|(_, v)| v.clone()).unwrap_or(Value::Null);
        let nums = |v: &Value| -> Vec<f64> { v.as_array().into_iter().flatten().filter_map(Value::as_f64).collect() };
        // The slot shown, on the rect the embed drew at, with a width and a height that are not zero.
        let on_bounds = |v: &Value| {
            let (b, f) = (nums(&v["bounds"]), nums(&v["slot"]["frame_top"]));
            b.len() == 4 && f.len() == 4 && b[2] > 0. && b[3] > 0. && f[2] > 0. && f[3] > 0. && b.iter().zip(&f).all(|(a, b)| (a - b).abs() < 0.5) && v["slot"]["hidden"] == false
        };
        let set = |id: &str, value: &str, cx: &mut AsyncApp| -> Result<()> {
            ensure!(window.update(cx, |c, _, cx| { let ok = c.plugin_set(pane, id, json!(value), cx); cx.notify(); ok })?, "the web embeds pane has no field {id}");
            Ok(())
        };
        macro_rules! until {
            ($what:expr, $ok:expr) => {{
                let mut now = Value::Null;
                for _ in 0..150 {
                    draw(window, None, cx)?;
                    pump(connection, 100, layouts, window, cx).await?;
                    draw(window, None, cx)?;
                    now = plugin_preview(window, pane, cx)?["embeds"].clone();
                    if $ok(&now) {
                        break;
                    }
                }
                ensure!($ok(&now), "GPUI's web embeds: {}: {now}", $what);
                now
            }};
        }
        // The Map, and the WebView naming nothing.
        let mapped = until!("the Map's slot should lie on its rect and look where the page says, with both pins", |e: &Value| {
            let m = embed(e, "Map");
            let map = &m["slot"]["map"];
            let c = nums(&map["center"]);
            on_bounds(&m) && map["set"] == true && map["markers"] == 2 && c.len() == 2 && (c[0] - 51.5).abs() < 0.01 && (c[1] + 0.12).abs() < 0.01
                && embed(e, "WebView")["note"] == "WebView names no url" && embed(e, "WebView")["slot"].is_null()
        });
        let m = embed(&mapped, "Map");
        let span = nums(&m["slot"]["map"]["span"]);
        ensure!(m["slot"]["map"]["asked"] == json!([51.5, -0.12, 0.2]) && span.len() == 2 && span.iter().any(|s| (s - 0.2).abs() < 0.05) && nums(&m["bounds"])[3] >= 159.5,
            "the Map should look 0.2 degrees across and be at least 160 tall: {m}");
        keys.push(m["key"].as_str().unwrap_or_default().to_owned());
        // The notes, and no slot for either.
        set(&url_field, "file:///etc/hosts", cx)?;
        until!("a file url should say the WebView shows only web addresses", |e: &Value| embed(e, "WebView")["note"] == "WebView shows only http and https addresses, not file:///etc/hosts" && embed(e, "WebView")["slot"].is_null());
        set(&artifact_field, "embedded", cx)?;
        until!("a url beside an artifact should say it names both", |e: &Value| embed(e, "WebView")["note"] == "WebView names both a url and an artifact" && embed(e, "WebView")["slot"].is_null());
        set(&artifact_field, "", cx)?;
        // Case 1: the served page, loaded in a slot on the embed's rect.
        set(&url_field, &served, cx)?;
        let loaded = until!("the WebView's slot should lie on its rect and load the served page", |e: &Value| {
            let w = embed(e, "WebView");
            on_bounds(&w) && w["slot"]["url"] == served.as_str() && w["slot"]["embedded"] == true && w["slot"]["text"] == "Embedded page"
        });
        let w = embed(&loaded, "WebView");
        let wb = nums(&w["bounds"]);
        ensure!((wb[3] - 200.).abs() < 0.5, "the WebView drew {}x{}, not 200 tall", wb[2], wb[3]);
        keys.push(w["key"].as_str().unwrap_or_default().to_owned());
        // The page as the window draws it, the two native views' own pixels laid over their slots.
        let body = plugin_body(window, pane, cx)?;
        let shots = output.join("gpui-plugin-embeds-web");
        shot(native, &shots, cx).await?;
        let frame_png = output.join("gpui-plugin-embeds-web-frame.png");
        draw(window, Some(frame_png.clone()), cx)?;
        let picture = output.join("gpui-plugin-embeds-web.png");
        {
            let mut frame = image::open(&frame_png)?.to_rgba8();
            let width = window.update(cx, |_, w, _| f32::from(w.viewport_size().width))?;
            let scale = f64::from(frame.width()) / f64::from(width.max(1.));
            for (v, suffix) in [(&w, "web"), (&m, "map")] {
                let f = nums(&v["slot"]["frame_top"]);
                let path = shots.join(format!("{}-{suffix}.png", v["key"].as_str().unwrap_or_default().replace('/', "_")));
                let page = image::open(&path).map_err(|e| anyhow::anyhow!("no picture of the {suffix} embed's view at {}: {e}", path.display()))?.to_rgba8();
                let page = image::imageops::resize(&page, (f[2] * scale) as u32, (f[3] * scale) as u32, image::imageops::FilterType::Triangle);
                image::imageops::overlay(&mut frame, &page, (f[0] * scale) as i64, (f[1] * scale) as i64);
            }
            let s = scale as f32;
            image::imageops::crop_imm(&frame, (body.0 * s) as u32, (body.1 * s) as u32, (body.2 * s) as u32, (body.3 * s) as u32).to_image().save(&picture)?;
        }
        // `wheel pane shot`: GPUI cuts the page from its frame and draws the two native views in.
        let swift = output.join("client-plugin-embeds-web.png");
        let (ok, _, err) = run_pumped(&["pane", "shot", pane, &swift.display().to_string()], connection, layouts, window, cx).await?;
        ensure!(ok, "pane shot of the web embeds pane: {err}");
        let shot_png = image::open(&swift)?.to_rgba8();
        let scale = f64::from(shot_png.width()) / f64::from(body.2.max(1.));
        ensure!((f64::from(shot_png.height()) - f64::from(body.3) * scale).abs() < 2., "pane shot of the web embeds pane should be its page {body:?}: {}x{}", shot_png.width(), shot_png.height());
        // The middle of each embed's slot holds its view's own pixels, never GPUI's empty slot under it.
        let frame = image::open(&frame_png)?.to_rgba8();
        let frame_scale = f64::from(frame.width()) / f64::from(window.update(cx, |_, w, _| f32::from(w.viewport_size().width))?.max(1.));
        for (v, what) in [(&w, "web page"), (&m, "map")] {
            let f = nums(&v["slot"]["frame_top"]);
            let (mx, my) = (f[0] + f[2] / 2., f[1] + f[3] / 2.);
            let mine = *shot_png.get_pixel(((mx - f64::from(body.0)) * scale) as u32, ((my - f64::from(body.1)) * scale) as u32);
            let under = *frame.get_pixel((mx * frame_scale) as u32, (my * frame_scale) as u32);
            ensure!(mine != under, "pane shot of the web embeds pane drew GPUI's empty slot {under:?} where the {what} lies, at ({mx}, {my})");
        }
        // Scrolled so the page's top cuts through the WebView: the slot follows the rect, its part above the page cut.
        let into = (wb[1] - f64::from(body.1)) as f32 + 60.;
        ensure!(window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, into, cx))?, "the web embeds pane is not previewed");
        let cut = until!("scrolled partly out of the page, the WebView's slot should follow its rect and be cut at the page's top", |e: &Value| {
            let w = embed(e, "WebView");
            let b = nums(&w["bounds"]);
            on_bounds(&w) && b[1] < f64::from(body.1) && w["slot"]["holes"].as_array().into_iter().flatten().any(|h| { let h = nums(h); h.len() == 4 && (h[1] + h[3] - f64::from(body.1)).abs() < 0.5 && (h[1] - b[1]).abs() < 0.5 })
        });
        ensure!(window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, 4000., cx))?, "the web embeds pane is not previewed");
        until!("scrolled out of the page, both slots should hide", |e: &Value| embed(e, "WebView")["slot"]["hidden"] == true && embed(e, "Map")["slot"]["hidden"] == true);
        ensure!(window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, 0., cx))?, "the web embeds pane is not previewed");
        until!("scrolled back, the WebView's slot should lie on its rect again", |e: &Value| on_bounds(&embed(e, "WebView")));
        // Case 3: the fixture's artifact, opened from wheeld's page in that artifact's store.
        set(&url_field, "", cx)?;
        set(&artifact_field, "embedded", cx)?;
        let store = wheel_gpui::artifact_page::store_id(None, &cwd, false, "embedded");
        let opened = until!("the artifact should open wheeld's page for it in its own store", |e: &Value| {
            let w = embed(e, "WebView");
            on_bounds(&w) && w["scope"] == "project" && w["id"].is_string() && w["slot"]["page"] == w["id"] && w["slot"]["store"] == store.as_str()
                && w["slot"]["text"] == "Embedded artifact"
        });
        let page_id = embed(&opened, "WebView")["id"].clone();
        set(&artifact_field, "no-such-artifact", cx)?;
        let refused = until!("a name with no artifact should show wheeld's refusal and no slot", |e: &Value| {
            let w = embed(e, "WebView");
            w["error"].as_str().is_some_and(|t| t.starts_with("no artifact no-such-artifact")) && w["slot"].is_null()
        });
        set(&artifact_field, "", cx)?;
        let out = json!({"web_embeds_ms": began.elapsed().as_millis() as u64, "served": served, "web": {"bounds": wb, "slot": w["slot"]["frame_top"]}, "map": {"bounds": m["bounds"], "slot": m["slot"]["map"]},
            "cut": embed(&cut, "WebView")["slot"]["holes"], "artifact": {"page": page_id, "store": store}, "refused": embed(&refused, "WebView")["error"], "pictures": [picture, swift]});
        eprintln!("wheel-gpui: web embeds in GPUI: {out}");
        Ok::<Value, anyhow::Error>(out)
    }.await;
    window.update(cx, |c, _, _| c.end_plugin(pane))?;
    draw(window, None, cx)?;
    let left: Vec<&String> = keys.iter().filter(|k| !native.embed_facts(k).is_null()).collect();
    let out = steps?;
    ensure!(left.is_empty(), "ending the preview left the embeds' slots open: {left:?}");
    Ok(out)
}

/// GPUI's own `ui.VideoStream` (wheel-4d1o.6), on a fresh preview of plugin pane `pane` showing the
/// gallery: each of its five `gallery.demo` streams asks wheeld for its socket, reads and decodes
/// the backend's 320x180 H.264 in its native slot (at least 10 frames, its size read from the
/// slot's own state, never compared with a drawn rect), and the first one's slot lies on the rect
/// the embed drew at. A click at that slot's middle, posted to the view the window's hit test
/// reaches there, and a key typed while it holds the keyboard reach the backend, whose
/// `gallery.input` feed GPUI's preview then shows: the click at (160, 90) in the video's pixels,
/// button 0, and the key `q` going up. The `plugin` op's `stream_click` and `stream_key` `q` then
/// reach it the same way, each adding two events to the backend's count. A click on the `input = false` stream sends nothing. The
/// page is cut to `gpui-plugin-gallery-stream.png` with each shown stream's last frame laid over
/// its slot.
async fn stream_embeds_in_gpui(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, native: &Native, output: &std::path::Path, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    ensure!(window.update(cx, |c, _, _| c.preview_plugin(pane))?, "preview_plugin found no plugin pane {pane} for the gallery's streams");
    let mut keys = vec![];
    let steps = async {
        let began = std::time::Instant::now();
        plugin_settled(connection, layouts, window, pane, "gallery streams", cx).await?;
        let nums = |v: &Value| -> Vec<f64> { v.as_array().into_iter().flatten().filter_map(Value::as_f64).collect() };
        // The gallery's VideoStreams the frame drew, top to bottom: each ViewThatFits also holds the layout it did not pick.
        let streams = |e: &Value| {
            let mut s: Vec<Value> = e.as_object().into_iter().flatten().filter(|(_, v)| v["component"] == "VideoStream" && v["stream"] == "gallery.demo" && v["drawn"] == true).map(|(_, v)| v.clone()).collect();
            s.sort_by(|a, b| nums(&a["bounds"]).get(1).partial_cmp(&nums(&b["bounds"]).get(1)).unwrap_or(std::cmp::Ordering::Equal));
            s
        };
        let decoding = |v: &Value| v["slot"]["stream"]["frames"].as_u64() >= Some(10) && v["slot"]["stream"]["video"] == json!([320, 180]);
        let input_text = |window: ClientWindow, cx: &mut AsyncApp| -> Result<Vec<String>> {
            Ok(plugin_entries(&plugin_preview(window, pane, cx)?).into_iter().map(|(_, _, t)| t).filter(|t| t.contains(" events; last: ") || t == "no input yet").collect())
        };
        macro_rules! until {
            ($what:expr, $ok:expr) => {{
                let mut now = Value::Null;
                for _ in 0..150 {
                    draw(window, None, cx)?;
                    pump(connection, 100, layouts, window, cx).await?;
                    draw(window, None, cx)?;
                    now = plugin_preview(window, pane, cx)?["embeds"].clone();
                    if $ok(&now) {
                        break;
                    }
                }
                ensure!($ok(&now), "GPUI's video streams: {}: {now}", $what);
                now
            }};
        }
        // The first stream at the top of the page: its whole rect inside the body.
        let body = plugin_body(window, pane, cx)?;
        let first = until!("the gallery should draw five gallery.demo VideoStreams", |e: &Value| streams(e).len() == 5 && streams(e).iter().all(|v| nums(&v["bounds"]).len() == 4 && nums(&v["bounds"])[3] > 0.));
        let top = nums(&streams(&first)[0]["bounds"])[1] - f64::from(body.1) - 8.;
        ensure!(window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, top as f32, cx))?, "the gallery is not previewed");
        let playing = until!("each of the five streams should decode at least 10 frames of 320x180 in its slot", |e: &Value| streams(e).len() == 5 && streams(e).iter().all(decoding));
        let all = streams(&playing);
        keys.extend(all.iter().filter_map(|v| v["key"].as_str().map(str::to_owned)));
        let shown = &all[0];
        let (b, f) = (nums(&shown["bounds"]), nums(&shown["slot"]["frame_top"]));
        ensure!(b.len() == 4 && f.len() == 4 && b[2] > 0. && (b[3] - 200.).abs() < 0.5 && b.iter().zip(&f).all(|(a, c)| (a - c).abs() < 0.5) && shown["slot"]["hidden"] == false,
            "the first stream's slot should lie on its 200-point rect: bounds {b:?} slot {f:?} hidden {}", shown["slot"]["hidden"]);
        ensure!(b[1] >= f64::from(body.1) - 0.5 && b[1] + b[3] <= f64::from(body.1 + body.3) + 0.5, "the first stream should lie inside the page's body {body:?}: {b:?}");
        ensure!(shown["input"] == true && shown["slot"]["stream"]["input"] == true && shown["slot"]["stream"]["note"].is_null() && shown["slot"]["stream"]["socket"].is_string(),
            "the first stream should take input, show no note and name its socket: {}", shown["slot"]["stream"]);
        let quiet = all.iter().find(|v| v["input"] == false).cloned().ok_or_else(|| anyhow::anyhow!("the gallery has no input = false stream: {all:?}"))?;
        let quiet_gain = all.iter().find_map(|v| v["slot"]["stream"]["gain"].as_f64().filter(|g| (g - 0.25).abs() < 0.001));
        ensure!(quiet_gain.is_some() && all.iter().any(|v| v["slot"]["stream"]["fills"] == true), "one stream should play at 0.25 and one fill its frame: {all:?}");
        ensure!(all.iter().any(|v| v["slot"]["corner_radius"] == 24.0), "the clipped stream's slot should be rounded to 24: {all:?}");
        // The click, at the middle of the first stream's slot, through the view the window's hit test reaches.
        let middle = [b[0] + b[2] / 2., b[1] + b[3] / 2.];
        let hit = native.call(json!({"op":"hit","point":middle}));
        ensure!(hit["class"] == "WheelStreamView" && hit["pane"] == shown["key"], "the middle of the first stream should hit its view: {hit}");
        let before = input_text(window, cx)?;
        native.call(json!({"op":"post_mouse","kind":"down","point":middle}));
        native.call(json!({"op":"post_mouse","kind":"up","point":middle}));
        let mut pointer = vec![];
        for _ in 0..100 {
            pump(connection, 100, layouts, window, cx).await?;
            draw(window, None, cx)?;
            pointer = input_text(window, cx)?;
            if pointer.iter().any(|t| t.contains("last: pointer") && t.contains(r#""kind":"up""#)) {
                break;
            }
        }
        ensure!(pointer.iter().any(|t| t.contains("last: pointer") && t.contains(r#""button":0"#) && t.contains(r#""kind":"up""#) && t.contains(r#""x":160"#) && t.contains(r#""y":90"#)),
            "a click at the middle of GPUI's stream should reach the backend at (160, 90): before {before:?}, now {pointer:?}");
        // The press gave the stream's view the keyboard: a key typed now goes to the backend.
        let key = shown["key"].as_str().unwrap_or_default().to_owned();
        let focused = native.embed_facts(&key)["focused"].clone();
        ensure!(focused == true, "the clicked stream's view should hold the keyboard: {}", native.embed_facts(&key));
        native.call(json!({"op":"post_key","text":"q","code":12}));
        let mut typed = vec![];
        for _ in 0..100 {
            pump(connection, 100, layouts, window, cx).await?;
            draw(window, None, cx)?;
            typed = input_text(window, cx)?;
            if typed.iter().any(|t| t.contains("last: key") && t.contains(r#""key":"q""#) && t.contains(r#""kind":"up""#)) {
                break;
            }
        }
        ensure!(typed.iter().any(|t| t.contains("last: key") && t.contains(r#""key":"q""#) && t.contains(r#""kind":"up""#)), "the key typed on GPUI's stream never reached the backend: {typed:?}");
        let sent = native.embed_facts(&key)["stream"]["inputs"].as_u64().unwrap_or(0);
        ensure!(sent >= 4, "the stream should count the click's two events and the key's two as sent: {}", native.embed_facts(&key)["stream"]);
        // The `plugin` op's stream_click and stream_key reach the backend too: each adds its down and up to the backend's count.
        let count = |texts: &[String]| texts.iter().find_map(|t| t.split_once(" events; last: ").and_then(|(n, _)| n.parse::<u64>().ok())).unwrap_or(0);
        macro_rules! touch {
            ($args:expr, $what:expr, $last:expr) => {{
                let from = count(&input_text(window, cx)?);
                let reply = plugin_op(window, pane, $args, cx)?;
                ensure!(reply["ok"] == true, "the plugin op's {} on gallery.demo: {reply}", $what);
                let mut now = vec![];
                for _ in 0..100 {
                    pump(connection, 100, layouts, window, cx).await?;
                    draw(window, None, cx)?;
                    now = input_text(window, cx)?;
                    if count(&now) >= from + 2 && now.iter().any($last) {
                        break;
                    }
                }
                ensure!(count(&now) >= from + 2 && now.iter().any($last), "the plugin op's {} never reached the backend: {from} events before, now {now:?}", $what);
                now
            }};
        }
        let op_click = touch!(json!({"action":"stream_click","component":"gallery.demo"}), "stream_click",
            |t: &String| t.contains("last: pointer") && t.contains(r#""button":0"#) && t.contains(r#""kind":"up""#) && t.contains(r#""x":160"#) && t.contains(r#""y":90"#));
        let op_key = touch!(json!({"action":"stream_key","component":"gallery.demo","value":"q"}), "stream_key",
            |t: &String| t.contains("last: key") && t.contains(r#""key":"q""#) && t.contains(r#""kind":"up""#));
        // The picture, before the page scrolls to the quiet stream.
        let shots = output.join("gpui-plugin-gallery-stream");
        shot(native, &shots, cx).await?;
        let frame_png = output.join("gpui-plugin-gallery-stream-frame.png");
        draw(window, Some(frame_png.clone()), cx)?;
        let picture = output.join("gpui-plugin-gallery-stream.png");
        let mut laid = 0;
        {
            let mut frame = image::open(&frame_png)?.to_rgba8();
            let width = window.update(cx, |_, w, _| f32::from(w.viewport_size().width))?;
            let scale = f64::from(frame.width()) / f64::from(width.max(1.));
            let now = plugin_preview(window, pane, cx)?["embeds"].clone();
            for v in streams(&now).iter().filter(|v| v["slot"]["hidden"] == false) {
                let f = nums(&v["slot"]["frame_top"]);
                let path = shots.join(format!("{}-stream.png", v["key"].as_str().unwrap_or_default().replace('/', "_")));
                let Ok(still) = image::open(&path) else { continue };
                let still = still.to_rgba8();
                // The picture as the layer places it: fitted inside the slot, or filling it and cut at its edges.
                let fills = v["slot"]["stream"]["fills"] == true;
                let (sw, sh) = (f64::from(still.width()), f64::from(still.height()));
                let s = if fills { (f[2] / sw).max(f[3] / sh) } else { (f[2] / sw).min(f[3] / sh) };
                let (w, h) = (sw * s, sh * s);
                let (x, y) = (f[0] + (f[2] - w) / 2., f[1] + (f[3] - h) / 2.);
                let mut slot = image::RgbaImage::from_pixel((f[2] * scale) as u32, (f[3] * scale) as u32, image::Rgba([0, 0, 0, 255]));
                let still = image::imageops::resize(&still, (w * scale) as u32, (h * scale) as u32, image::imageops::FilterType::Triangle);
                image::imageops::overlay(&mut slot, &still, ((x - f[0]) * scale) as i64, ((y - f[1]) * scale) as i64);
                // Only the part of the slot inside the page's body shows.
                let (top, bottom) = (f64::from(body.1).max(f[1]), f64::from(body.1 + body.3).min(f[1] + f[3]));
                if bottom > top {
                    let part = image::imageops::crop_imm(&slot, 0, ((top - f[1]) * scale) as u32, slot.width(), ((bottom - top) * scale) as u32).to_image();
                    image::imageops::overlay(&mut frame, &part, (f[0] * scale) as i64, (top * scale) as i64);
                    laid += 1;
                }
            }
            let s = scale as f32;
            image::imageops::crop_imm(&frame, (body.0 * s) as u32, (body.1 * s) as u32, (body.2 * s) as u32, (body.3 * s) as u32).to_image().save(&picture)?;
        }
        ensure!(laid >= 1, "no stream's picture was laid over GPUI's page: {}", shots.display());
        // The input = false stream: its view takes the press, and sends nothing.
        let quiet_key = quiet["key"].as_str().unwrap_or_default().to_owned();
        let qb = nums(&quiet["bounds"]);
        ensure!(window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, (top + qb[1] - b[1]) as f32, cx))?, "the gallery is not previewed");
        let placed = until!("scrolled to it, the input = false stream's slot should lie on its rect", |e: &Value| {
            let q = e.as_object().into_iter().flatten().find(|(_, v)| v["key"] == quiet_key.as_str()).map(|(_, v)| v.clone()).unwrap_or(Value::Null);
            let (b, f) = (nums(&q["bounds"]), nums(&q["slot"]["frame_top"]));
            b.len() == 4 && f.len() == 4 && b.iter().zip(&f).all(|(a, c)| (a - c).abs() < 0.5) && q["slot"]["hidden"] == false
        });
        let q = placed.as_object().into_iter().flatten().find(|(_, v)| v["key"] == quiet_key.as_str()).map(|(_, v)| v.clone()).unwrap_or(Value::Null);
        let qb = nums(&q["bounds"]);
        let quiet_middle = [qb[0] + qb[2] / 2., qb[1] + qb[3] / 2.];
        let hit = native.call(json!({"op":"hit","point":quiet_middle}));
        ensure!(hit["class"] == "WheelStreamView" && hit["pane"] == quiet_key.as_str(), "the middle of the input = false stream should hit its view: {hit}");
        let count_before = input_text(window, cx)?;
        native.call(json!({"op":"post_mouse","kind":"down","point":quiet_middle}));
        native.call(json!({"op":"post_mouse","kind":"up","point":quiet_middle}));
        for _ in 0..10 {
            pump(connection, 100, layouts, window, cx).await?;
            draw(window, None, cx)?;
        }
        let count_after = input_text(window, cx)?;
        let quiet_facts = native.embed_facts(&quiet_key)["stream"].clone();
        ensure!(quiet_facts["inputs"] == 0 && quiet_facts["input"] == false && count_after == count_before,
            "the input = false stream should send nothing: {quiet_facts}; the backend saw {count_before:?} then {count_after:?}");
        let out = json!({"stream_embeds_ms": began.elapsed().as_millis() as u64, "streams": all.iter().map(|v| v["slot"]["stream"].clone()).collect::<Vec<_>>(),
            "first": {"bounds": b, "slot": f}, "click": pointer, "key": typed, "op_click": op_click, "op_key": op_key, "quiet": quiet_facts, "picture": picture});
        eprintln!("wheel-gpui: video streams in GPUI: {out}");
        Ok::<Value, anyhow::Error>(out)
    }.await;
    window.update(cx, |c, _, _| c.end_plugin(pane))?;
    draw(window, None, cx)?;
    let left: Vec<&String> = keys.iter().filter(|k| !native.embed_facts(k).is_null()).collect();
    let out = steps?;
    ensure!(left.is_empty(), "ending the preview left the streams' slots open: {left:?}");
    Ok(out)
}

/// The gallery drawn by GPUI (wheel-4d1o.2): the client runs the gallery's script itself on its
/// own connection (`preview_plugin`) and draws its tree in the pane's slot. Case 1: the tree
/// settles with no error. Then page by page, scrolled through the `plugin` op's `scroll`, GPUI's
/// picture of each page, and each class's Card cut from it. Cases 2 to 4: a
/// TextField's value set through GPUI reaches the script, a Button pressed through GPUI changes
/// the script's state, and `wheel pane reload` runs the script from the top. Cases 5 to 7
/// (wheel-4d1o.3) run before the reload: a header click sorts the view-sorted Table and flips
/// it, and leaves the page-sorted one as sent; the Modal's trigger opens its sheet and Done
/// closes it; the table rows' ViewThatFits choose their wide child at the pane's width and
/// their stacked one at 420 points. Case 8 (wheel-4d1o.9): the ColorPicker's well opens the
/// colour panel, whose colour reaches the node as uppercase hex, and the ShareLink builds the share
/// picker with its URL. Case 9 (wheel-4d1o.9): the date-and-time DateTimeInput's day, clicked and
/// stepped with Up, and its hour, clicked and typed, write the ISO value Swift writes.
async fn gallery_in_gpui(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, output: &std::path::Path, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    let preview = |window: ClientWindow, cx: &mut AsyncApp| plugin_preview(window, pane, cx);
    ensure!(window.update(cx, |c, _, _| c.preview_plugin(pane))?, "preview_plugin found no plugin pane {pane}");
    // Case 1: the tree, settled.
    let ours = plugin_settled(connection, layouts, window, pane, "gallery", cx).await?;
    let body = plugin_body(window, pane, cx)?;
    let root = window.update(cx, |c, _, _| c.control_bounds(pane, "root"))?.ok_or_else(|| anyhow::anyhow!("the GPUI gallery drew no root"))?;
    let (page_h, content_h) = (body.3, root.3);
    ensure!(page_h > 100. && content_h > page_h, "the GPUI gallery should be taller than its pane: body {body:?} root {root:?}");
    let cut = |window: ClientWindow, rect: (f32, f32, f32, f32), path: &std::path::Path, cx: &mut AsyncApp| cut_picture(window, body, rect, path, cx);
    let scroll_to = |window: ClientWindow, y: f32, cx: &mut AsyncApp| -> Result<()> {
        ensure!(window.update(cx, |c, _, cx| c.plugin_preview_scroll(pane, y, cx))?, "the gallery is not previewed");
        draw(window, None, cx)
    };
    // Page by page, through the pane's own scroll: the top, then a page down each time.
    let pages = ((content_h / page_h).ceil() as usize).min(40);
    for k in 0..pages {
        let args = if k == 0 { json!({"action":"scroll","to":"top"}) } else { json!({"action":"scroll","dy":page_h}) };
        let sent = plugin_op(window, pane, args.clone(), cx)?;
        ensure!(sent["ok"] == true, "the gallery refused {args}: {sent}");
        draw(window, None, cx)?;
        cut(window, body, &output.join(format!("gpui-gallery-page-{k:02}.png")), cx)?;
    }
    // Each class is a Card whose first Text is its heading.
    let mut classes = vec![];
    for (i, (id, kind, _)) in ours.iter().enumerate() {
        if kind != "Card" {
            continue;
        }
        let Some((_, _, heading)) = ours[i + 1..].iter().find(|(_, k, _)| k == "Text") else { continue };
        scroll_to(window, 0., cx)?;
        let Some(at) = window.update(cx, |c, _, _| c.control_bounds(pane, id))? else { continue };
        scroll_to(window, at.1 - body.1, cx)?;
        let Some(card) = window.update(cx, |c, _, _| c.control_bounds(pane, id))? else { continue };
        let slug: String = heading.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        cut(window, card, &output.join(format!("gpui-class-{slug}.png")), cx)?;
        classes.push(json!({"class": heading, "card": id, "size": [card.2, card.3]}));
    }
    ensure!(classes.len() >= 9, "the GPUI gallery drew {} class Cards, not 9: {classes:?}", classes.len());
    scroll_to(window, 0., cx)?;
    // Case 2: a TextField's value set as typing sets it reaches the script and stays drawn.
    let field = ours.iter().find(|(_, k, _)| k == "TextField").map(|(id, ..)| id.clone()).ok_or_else(|| anyhow::anyhow!("the gallery has no TextField"))?;
    ensure!(window.update(cx, |c, _, cx| { let ok = c.plugin_set(pane, &field, json!("typed in GPUI"), cx); cx.notify(); ok })?, "plugin_set {field} refused");
    draw(window, None, cx)?;
    let typed = preview(window, cx)?;
    ensure!(typed["fields"][&field] == "typed in GPUI", "GPUI's input for {field} does not show the set value: {}", typed["fields"]);
    // Case 3: pressing a Button runs the script's update.
    let mut pressed = None;
    for (id, ..) in ours.iter().filter(|(_, k, _)| k == "Button") {
        let s0 = preview(window, cx)?["state"].clone();
        window.update(cx, |c, _, cx| { let ok = c.plugin_press(pane, id, cx); cx.notify(); ok })?;
        draw(window, None, cx)?;
        if preview(window, cx)?["state"] != s0 {
            pressed = Some(id.clone());
            break;
        }
    }
    ensure!(pressed.is_some(), "no Button pressed through GPUI changed the gallery's state");
    // Each row of a gallery table is a ViewThatFits of its columns and the same row stacked, so
    // every example is in the tree twice; the copy a case drives is the one GPUI drew, which
    // recorded its bounds in the last frame.
    let drawn_copy = |window: ClientWindow, id: &str, cx: &mut AsyncApp| window.update(cx, |c, _, _| c.control_bounds(pane, id).is_some());
    // Case 5: a header click sorts a Table the view sorts and a second flips it; a Table with a
    // sortAction keeps the page's order. The gallery's view-sorted Table sends rows a to e titled
    // First row, Second row, Link, Button, ProgressView; its page-sorted one sends b, then a.
    let rows_of = |p: &Value, table: &str| -> Vec<String> { p["tables"][table].as_array().into_iter().flatten().filter_map(|l| l["row"].as_str().map(str::to_owned)).collect() };
    draw(window, None, cx)?;
    let drawn = preview(window, cx)?;
    let sending = |want: &[&str], cx: &mut AsyncApp| -> Result<String> {
        for t in drawn["tables"].as_object().into_iter().flatten().map(|(t, _)| t).filter(|t| rows_of(&drawn, t) == want) {
            if drawn_copy(window, &format!("{t}#rows"), cx)? {
                return Ok(t.clone());
            }
        }
        anyhow::bail!("the GPUI gallery draws no Table with rows {want:?} in the page's order: {}", drawn["tables"])
    };
    let (viewed, paged) = (sending(&["a", "b", "c", "d", "e"], cx)?, sending(&["b", "a"], cx)?);
    let mut sorted = vec![];
    for (asc, want) in [(true, ["d", "a", "c", "e", "b"]), (false, ["b", "e", "c", "a", "d"])] {
        window.update(cx, |c, _, cx| c.plugin_table_sort(pane, &viewed, "title", cx))?;
        draw(window, None, cx)?;
        let p = preview(window, cx)?;
        let rows = rows_of(&p, &viewed);
        ensure!(rows == want && p["sorts"][&viewed] == json!({"key": "title", "asc": asc}),
            "a {} header click on Title of {viewed} should draw {want:?} sorted {}: rows {rows:?}, sort {}", if asc { "first" } else { "second" }, if asc { "ascending" } else { "descending" }, p["sorts"][&viewed]);
        sorted.push(rows);
    }
    window.update(cx, |c, _, cx| c.plugin_table_sort(pane, &paged, "title", cx))?;
    draw(window, None, cx)?;
    let p = preview(window, cx)?;
    ensure!(rows_of(&p, &paged) == ["b", "a"] && p["sorts"][&paged].is_null(),
        "a header click on {paged}, whose page owns the sort and ignores sortAction, should keep its rows as sent: rows {:?}, view sort {}", rows_of(&p, &paged), p["sorts"][&paged]);
    // Case 6: the Modal's trigger, pressed where GPUI drew it, opens its sheet over the page, and the sheet's Done closes it.
    let mut modal = None;
    for (id, ..) in ours.iter().filter(|(_, k, _)| k == "Modal") {
        if drawn_copy(window, id, cx)? {
            modal = Some(id.clone());
            break;
        }
    }
    let modal = modal.ok_or_else(|| anyhow::anyhow!("GPUI drew none of the gallery's Modals"))?;
    let trigger = format!("{modal}@trigger");
    ensure!(ours.iter().any(|(id, k, _)| *id == trigger && k == "Button"), "the gallery's Modal {modal} has no trigger Button {trigger}");
    scroll_to(window, 0., cx)?;
    let at = window.update(cx, |c, _, _| c.control_bounds(pane, &trigger))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {trigger}"))?;
    scroll_to(window, (at.1 - body.1 - 40.).max(0.), cx)?;
    press_recorded(window, pane, &trigger, cx)?;
    let open = |p: &Value| p["open"].as_array().is_some_and(|o| o.contains(&json!(modal)));
    let p = preview(window, cx)?;
    let sheet = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{modal}#sheet")))?;
    ensure!(open(&p) && sheet.is_some(), "pressing {trigger} should open {modal}'s sheet: open {} sheet {sheet:?}", p["open"]);
    // Case 6i (wheel-kldeg.9): a containerRelativeFrame view inside the sheet takes its share of the sheet's own width,
    // as SwiftUI's macOS sheet measures: half of the 380 pt the sheet's content makes it, not half of the page.
    let half = {
        let mut got = None;
        for _ in 0..40 {
            draw(window, None, cx)?;
            let sheet = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{modal}#sheet")))?;
            let bar = window.update(cx, |c, _, _| c.controls_drawn(pane))?.into_iter().find(|(id, _)| id.ends_with("/=sheet-half")).map(|(_, b)| b);
            if let (Some(s), Some(b)) = (sheet, bar) && (b.2 - (s.2 - 2.) / 2.).abs() < 1.5 && b.2 > 0. {
                got = Some((s, b));
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
        }
        let (s, b) = got.ok_or_else(|| anyhow::anyhow!("the sheet-half bar in {modal}'s sheet never drew half the sheet's width"))?;
        json!({"sheet": [s.2, s.3], "bar": [b.2, b.3]})
    };
    let sheet_png = output.join("gpui-gallery-modal-sheet.png");
    cut(window, sheet.unwrap(), &sheet_png, cx)?;
    press_recorded(window, pane, &format!("{modal}#done"), cx)?;
    let p = preview(window, cx)?;
    let left = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{modal}#sheet")))?;
    ensure!(!open(&p) && left.is_none(), "pressing Done on {modal}'s sheet should close it: open {} sheet {left:?}", p["open"]);
    // Case 6b: focusable and focused. A real click on each box of the focus row gives it the keyboard, draws its
    // ring and raises `focused`; Focus Second moves the keyboard from First by the script's binding; the pane
    // losing the keyboard raises `focused = false`; and a binding set while another pane holds the keyboard moves
    // no keyboard out of that pane (ADR-0066).
    let focus = {
        let caption = |p: &Value| p["components"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).find(|t| t.starts_with("holds the keyboard: ")).map(str::to_owned).unwrap_or_default();
        window.update(cx, |c, _, cx| { c.focus_pane(pane); cx.notify() })?;
        scroll_to(window, 0., cx)?;
        let boxes: Vec<String> = window.update(cx, |c, _, _| c.controls_drawn(pane))?.into_iter().filter_map(|(id, _)| id.strip_suffix("#focus").map(str::to_owned)).collect();
        ensure!(boxes.len() >= 2, "GPUI drew {} focusable boxes in the gallery's focus row, not 2: {boxes:?}", boxes.len());
        let (first, second) = (boxes[0].clone(), boxes[1].clone());
        let at = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{first}#focus")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {first}#focus"))?;
        scroll_to(window, (at.1 - body.1 - 60.).max(0.), cx)?;
        let mut seen = vec![];
        for (id, word) in [(&first, "first"), (&second, "second")] {
            press_recorded(window, pane, &format!("{id}#focus"), cx)?;
            draw(window, None, cx)?;
            let p = preview(window, cx)?;
            ensure!(p["focus"]["held"] == json!(id) && p["focus"]["heard"] == json!(id) && caption(&p) == format!("holds the keyboard: {word}"),
                "a click on {id} should give it the keyboard and tell the script {word}: focus {} caption {:?}", p["focus"], caption(&p));
            seen.push(caption(&p));
        }
        let ring_png = output.join("gpui-gallery-focus-ring.png");
        let row = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{second}#focus")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {second}#focus"))?;
        cut(window, (body.0, row.1 - 12., body.2, row.3 + 40.), &ring_png, cx)?;
        press_recorded(window, pane, &format!("{first}#focus"), cx)?;
        // The Button whose label Text reads Focus Second: the nearest Button before that Text.
        let label = ours.iter().position(|(_, k, t)| k == "Text" && t == "Focus Second").ok_or_else(|| anyhow::anyhow!("the gallery has no Focus Second label"))?;
        let button = ours[..label].iter().rev().find(|(_, k, _)| k == "Button").map(|(id, ..)| id.clone()).ok_or_else(|| anyhow::anyhow!("the gallery has no Focus Second button"))?;
        window.update(cx, |c, _, cx| { let ok = c.plugin_press(pane, &button, cx); cx.notify(); ok })?;
        draw(window, None, cx)?;
        draw(window, None, cx)?;
        let p = preview(window, cx)?;
        ensure!(p["focus"]["held"] == json!(second) && caption(&p) == "holds the keyboard: second", "Focus Second should move the keyboard from {first} to {second}: focus {} caption {:?}", p["focus"], caption(&p));
        seen.push(caption(&p));
        // A press elsewhere in the pane that has the keyboard leaves the view its focus.
        window.update(cx, |c, _, cx| { c.focus_pane(pane); cx.notify() })?;
        draw(window, None, cx)?;
        let p = preview(window, cx)?;
        ensure!(p["focus"]["held"] == json!(second) && caption(&p) == "holds the keyboard: second", "a press on the pane itself should leave {second} the keyboard: focus {} caption {:?}", p["focus"], caption(&p));
        window.update(cx, |c, _, cx| { c.focus_pane("elsewhere"); cx.notify() })?;
        draw(window, None, cx)?;
        let p = preview(window, cx)?;
        ensure!(p["focus"]["heard"].is_null() && caption(&p) == "holds the keyboard: none", "the pane losing the keyboard should tell the script: focus {} caption {:?}", p["focus"], caption(&p));
        seen.push(caption(&p));
        window.update(cx, |c, _, cx| { let ok = c.plugin_press(pane, &button, cx); cx.notify(); ok })?;
        draw(window, None, cx)?;
        draw(window, None, cx)?;
        let held = window.update(cx, |c, _, _| c.focus.current.clone())?;
        let p = preview(window, cx)?;
        ensure!(held.as_deref() == Some("elsewhere") && p["focus"]["heard"].is_null() && caption(&p) == "holds the keyboard: none",
            "a focused binding set in {pane} while another pane holds the keyboard should be refused and set back: keyboard {held:?} focus {} caption {:?}", p["focus"], caption(&p));
        seen.push(caption(&p));
        window.update(cx, |c, _, cx| { c.focus_pane(pane); cx.notify() })?;
        json!({"first": first, "second": second, "captions": seen, "ring": ring_png})
    };
    // Case 6e (wheel-kldeg.4): onKeyPress, onExitCommand and keyboardShortcut. With the key row's box clicked, Left
    // reaches its keys onKeyPress, a letter its characters onKeyPress, a digit neither, Escape its onExitCommand,
    // ⌘B presses Bump, ⌘? (⇧/) presses Help and Return presses the defaultAction Button.
    let keys = {
        let caption = |p: &Value| p["components"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).find(|t| t.starts_with("last key: ")).map(str::to_owned).unwrap_or_default();
        let label = ours.iter().find(|(_, k, t)| k == "Text" && t == "Keys").map(|(id, ..)| id.clone()).ok_or_else(|| anyhow::anyhow!("the gallery has no Keys box"))?;
        scroll_to(window, 0., cx)?;
        let at = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{label}#focus")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {label}#focus"))?;
        scroll_to(window, (at.1 - body.1 - 60.).max(0.), cx)?;
        press_recorded(window, pane, &format!("{label}#focus"), cx)?;
        draw(window, None, cx)?;
        let held = preview(window, cx)?["focus"]["held"].clone();
        ensure!(held == json!(label), "a click on the Keys box should give it the keyboard: held {held}");
        let mut seen = vec![];
        for (typed, char, want) in [
            ("left", None, "last key: leftArrow (down), bumps: 0"),
            ("a", Some("a"), "last key: a (down), bumps: 0"),
            ("5", Some("5"), "last key: a (down), bumps: 0"),
            ("escape", None, "last key: exit command, bumps: 0"),
            ("cmd-b", None, "last key: exit command, bumps: 1"),
            ("cmd-shift-/", None, "last key: exit command, bumps: 2"),
            ("enter", None, "last key: exit command, bumps: 3"),
        ] {
            let mut keystroke = gpui::Keystroke::parse(typed)?;
            keystroke.key_char = char.map(str::to_owned);
            window.update(cx, |c, _, cx| { c.key(&gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }, cx); cx.notify() })?;
            draw(window, None, cx)?;
            let p = preview(window, cx)?;
            ensure!(caption(&p) == want, "after {typed} with the Keys box holding the keyboard the row should read {want:?}: {:?}", caption(&p));
            seen.push(caption(&p));
        }
        let keys_png = output.join("gpui-gallery-keys.png");
        let row = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{label}#focus")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {label}#focus"))?;
        cut(window, (body.0, row.1 - 12., body.2, row.3 + 40.), &keys_png, cx)?;
        json!({"box": label, "captions": seen, "picture": keys_png})
    };
    // Case 6f (wheel-kldeg.5): onTapGesture(count:) and SpatialTapGesture. A click on the tap box raises its count 1
    // tap, and a click the system counts as the second raises its count 2 tap alone; a click 30 points in and 10 down
    // from the spatial box's corner raises that place.
    let tapping = {
        let caption = |p: &Value| p["components"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).find(|t| t.starts_with("single taps: ")).map(str::to_owned).unwrap_or_default();
        let label = ours.iter().find(|(_, k, t)| k == "Text" && t == "Tap or double-tap").map(|(id, ..)| id.clone()).ok_or_else(|| anyhow::anyhow!("the gallery has no tap box"))?;
        scroll_to(window, 0., cx)?;
        let at = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{label}#tap3")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {label}#tap3"))?;
        scroll_to(window, (at.1 - body.1 - 60.).max(0.), cx)?;
        let click = |at: (f32, f32), clicks: usize, cx: &mut AsyncApp| -> Result<()> {
            let at = gpui::point(gpui::px(at.0), gpui::px(at.1));
            let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::default());
            gpui_input(window.into(), gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at, pressed_button: None, modifiers }), cx)?;
            gpui_input(window.into(), gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: at, modifiers, click_count: clicks, first_mouse: false }), cx)?;
            gpui_input(window.into(), gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position: at, modifiers, click_count: clicks }), cx)?;
            draw(window, None, cx)
        };
        let bounds = |id: String, cx: &mut AsyncApp| -> Result<(f32, f32, f32, f32)> {
            draw(window, None, cx)?;
            window.update(cx, |c, _, _| c.control_bounds(pane, &id))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {id}"))
        };
        let b = bounds(format!("{label}#tap3"), cx)?;
        let mut seen = vec![];
        for (clicks, want) in [(1, "single taps: 1, double taps: 0, spatial tap at: none"), (2, "single taps: 1, double taps: 1, spatial tap at: none")] {
            click((b.0 + b.2 / 2., b.1 + b.3 / 2.), clicks, cx)?;
            let got = caption(&preview(window, cx)?);
            ensure!(got == want, "after click number {clicks} on the tap box the row should read {want:?}: {got:?}");
            seen.push(got);
        }
        let spatial = window.update(cx, |c, _, _| c.controls_drawn(pane))?.into_iter().find(|(id, _)| id.ends_with("/=spatial-box#tap3")).map(|(id, _)| id)
            .ok_or_else(|| anyhow::anyhow!("GPUI drew no spatial-box in the gallery"))?;
        let s = bounds(spatial, cx)?;
        click((s.0 + 30., s.1 + 10.), 1, cx)?;
        let got = caption(&preview(window, cx)?);
        ensure!(got == "single taps: 1, double taps: 1, spatial tap at: 30, 10", "a tap 30 across and 10 down in the spatial box should raise that place: {got:?}");
        seen.push(got);
        let png = output.join("gpui-gallery-taps.png");
        cut(window, (body.0, b.1.min(s.1) - 12., body.2, b.3.max(s.3) + 60.), &png, cx)?;
        json!({"captions": seen, "picture": png})
    };
    // Case 6h (wheel-kldeg.8): a TextField in the focus row takes the keyboard, in the window as well as in the pane. A real
    // click on it gives its input the window's focus and tells the script; Focus Second takes it away again; the Focus
    // field Button's binding gives it back without a click.
    let field_focus = {
        let caption = |p: &Value| p["components"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).find(|t| t.starts_with("holds the keyboard: ")).map(str::to_owned).unwrap_or_default();
        let label = ours.iter().position(|(_, k, t)| k == "Text" && t == "Focus field").ok_or_else(|| anyhow::anyhow!("the gallery has no Focus field label"))?;
        let field = ours[..label].iter().rev().find(|(_, k, _)| k == "TextField").map(|(id, ..)| id.clone()).ok_or_else(|| anyhow::anyhow!("the gallery has no focus-row TextField"))?;
        let button = ours[..label].iter().rev().find(|(_, k, _)| k == "Button").map(|(id, ..)| id.clone()).ok_or_else(|| anyhow::anyhow!("the gallery has no Focus field button"))?;
        let second = ours.iter().position(|(_, k, t)| k == "Text" && t == "Focus Second").ok_or_else(|| anyhow::anyhow!("the gallery has no Focus Second label"))?;
        let second = ours[..second].iter().rev().find(|(_, k, _)| k == "Button").map(|(id, ..)| id.clone()).ok_or_else(|| anyhow::anyhow!("the gallery has no Focus Second button"))?;
        window.update(cx, |c, _, cx| { c.focus_pane(pane); cx.notify() })?;
        scroll_to(window, 0., cx)?;
        draw(window, None, cx)?;
        let at = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{field}#field")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {field}#field"))?;
        scroll_to(window, (at.1 - body.1 - 60.).max(0.), cx)?;
        let held = |cx: &mut AsyncApp| -> Result<(Option<String>, String)> {
            draw(window, None, cx)?;
            draw(window, None, cx)?;
            let p = preview(window, cx)?;
            Ok((window.update(cx, |c, window, cx| c.plugin_field_focused(pane, window, cx))?, caption(&p)))
        };
        press_recorded(window, pane, &format!("{field}#field"), cx)?;
        let clicked = held(cx)?;
        ensure!(clicked.0.as_deref() == Some(field.as_str()) && clicked.1 == "holds the keyboard: field", "a click on the TextField should give its input the window's keyboard and tell the script: {clicked:?}");
        window.update(cx, |c, _, cx| { let ok = c.plugin_press(pane, &second, cx); cx.notify(); ok })?;
        let away = held(cx)?;
        ensure!(away.0.is_none() && away.1 == "holds the keyboard: second", "Focus Second should take the keyboard from the TextField: {away:?}");
        window.update(cx, |c, _, cx| { let ok = c.plugin_press(pane, &button, cx); cx.notify(); ok })?;
        let bound = held(cx)?;
        ensure!(bound.0.as_deref() == Some(field.as_str()) && bound.1 == "holds the keyboard: field", "Focus field should give the TextField's input the keyboard by its binding: {bound:?}");
        let png = output.join("gpui-gallery-field-focus.png");
        let row = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{field}#field")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {field}#field"))?;
        cut(window, (body.0, row.1 - 12., body.2, row.3 + 40.), &png, cx)?;
        window.update(cx, |c, _, cx| { let ok = c.plugin_press(pane, &second, cx); cx.notify(); ok })?;
        draw(window, None, cx)?;
        json!({"clicked": clicked.1, "away": away.1, "bound": bound.1, "picture": png})
    };
    // Case 6g (wheel-kldeg.6): DragGesture, LongPressGesture. A drag of 40 across and 20 down on the drag box raises
    // onChanged along the way and onEnded at the release, and the script moves the box by it; a press held past 1 s on the
    // long-press box raises onEnded once, a press released at 0.3 s raises nothing.
    let gestures = {
        let caption = |p: &Value| p["components"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).find(|t| t.starts_with("dragged to ")).map(str::to_owned).unwrap_or_default();
        let find = |suffix: &str, cx: &mut AsyncApp| -> Result<(String, (f32, f32, f32, f32))> {
            window.update(cx, |c, _, _| c.controls_drawn(pane))?.into_iter().find(|(id, _)| id.ends_with(suffix)).ok_or_else(|| anyhow::anyhow!("GPUI drew no {suffix} in the gallery"))
        };
        let drag_label = ours.iter().find(|(_, k, t)| k == "Text" && t == "drag me").map(|(id, ..)| id.clone()).ok_or_else(|| anyhow::anyhow!("the gallery has no drag box"))?;
        scroll_to(window, 0., cx)?;
        let (_, at) = find("/=long-box#press3", cx)?;
        scroll_to(window, (at.1 - body.1 - 60.).max(0.), cx)?;
        draw(window, None, cx)?;
        let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::default());
        let pt = |x: f32, y: f32| gpui::point(gpui::px(x), gpui::px(y));
        let b = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{drag_label}#drag4")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {drag_label}#drag4"))?;
        let from = (b.0 + 6., b.1 + 6.);
        gpui_input(window.into(), gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: pt(from.0, from.1), pressed_button: None, modifiers }), cx)?;
        gpui_input(window.into(), gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: pt(from.0, from.1), modifiers, click_count: 1, first_mouse: false }), cx)?;
        for step in 1..=4 {
            gpui_input(window.into(), gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: pt(from.0 + 10. * step as f32, from.1 + 5. * step as f32), pressed_button: Some(button), modifiers }), cx)?;
            cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
        }
        let mid = caption(&preview(window, cx)?);
        gpui_input(window.into(), gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position: pt(from.0 + 40., from.1 + 20.), modifiers, click_count: 1 }), cx)?;
        draw(window, None, cx)?;
        let got = caption(&preview(window, cx)?);
        ensure!(mid.starts_with("dragged to 40, 20 ") && got.starts_with("dragged to 40, 20 "), "a drag of 40 across and 20 down should move the box by it: during {mid:?}, after {got:?}");
        let long = find("/=long-box#press3", cx)?.1;
        let mut seen = vec![];
        for ms in [300u64, 1300] {
            let at = pt(long.0 + 20., long.1 + 10.);
            gpui_input(window.into(), gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at, pressed_button: None, modifiers }), cx)?;
            gpui_input(window.into(), gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position: at, modifiers, click_count: 1, first_mouse: false }), cx)?;
            cx.background_executor().timer(std::time::Duration::from_millis(ms)).await;
            gpui_input(window.into(), gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position: at, modifiers, click_count: 1 }), cx)?;
            draw(window, None, cx)?;
            seen.push(caption(&preview(window, cx)?));
        }
        let (short, long_text) = (seen[0].clone(), seen[1].clone());
        ensure!(short.contains("long presses: 0,") && long_text.contains("long presses: 1,"), "a press of 0.3 s raises nothing and one of 1.3 s raises once: {short:?} then {long_text:?}");
        // A pinch of +0.5 then +0.2 over the magnify box ends at 1.7; each step and the end reach the script.
        let magnify = find("/=magnify-box#magnify3", cx)?.1;
        let over = pt(magnify.0 + 20., magnify.1 + 10.);
        for (delta, phase) in [(0.5f32, gpui::TouchPhase::Started), (0.2, gpui::TouchPhase::Moved)] {
            gpui_input(window.into(), gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: over, pressed_button: None, modifiers }), cx)?;
            gpui_input(window.into(), gpui::PlatformInput::Pinch(gpui::PinchEvent { position: over, delta, modifiers, phase }), cx)?;
            draw(window, None, cx)?;
        }
        let pinching = caption(&preview(window, cx)?);
        gpui_input(window.into(), gpui::PlatformInput::Pinch(gpui::PinchEvent { position: over, delta: 0., modifiers, phase: gpui::TouchPhase::Ended }), cx)?;
        draw(window, None, cx)?;
        let pinched = caption(&preview(window, cx)?);
        ensure!(pinching.ends_with("magnification: 1.70") && pinched.ends_with("magnification: 1.70"), "a pinch of +0.5 then +0.2 should read 1.70 while it goes and after it ends: {pinching:?} then {pinched:?}");
        let png = output.join("gpui-gallery-gestures.png");
        cut(window, (body.0, b.1.min(long.1) - 40., body.2, 140.), &png, cx)?;
        json!({"during": mid, "after": got, "long": long_text, "picture": png})
    };
    // Case 6c (wheel-kldeg.1): the gallery's 486x1018 picture, resizable, in frame maxWidth and maxHeight infinity in a
    // 240x160 box. scaledToFit draws it whole and centred, 160 tall and 160 * 486 / 1018 wide; scaledToFill covers the box.
    let sizing = {
        let drawn = |key: &str, cx: &mut AsyncApp| -> Result<Option<((f32, f32, f32, f32), (f32, f32, f32, f32))>> {
            let all = window.update(cx, |c, _, _| c.controls_drawn(pane))?;
            let suffix = format!("/={key}");
            // Only the copy a ViewThatFits draws records its bounds.
            let image = all.iter().find(|(id, _)| id.strip_suffix("#image").is_some_and(|i| i.ends_with(&suffix)));
            let boxed = all.iter().find(|(id, _)| id.ends_with(&format!("/={key}-box")));
            Ok(image.zip(boxed).map(|((_, i), (_, b))| (*i, *b)))
        };
        let mut found = None;
        for _ in 0..40 {
            scroll_to(window, 0., cx)?;
            if let Some((_, b)) = drawn("fit-tall", cx)? {
                scroll_to(window, (b.1 - body.1 - 40.).max(0.), cx)?;
            }
            draw(window, None, cx)?;
            if let (Some(fit), Some(fill)) = (drawn("fit-tall", cx)?, drawn("fill-tall", cx)?) && fit.0.3 > 0. {
                found = Some((fit, fill));
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
        }
        let ((fit, fit_box), (fill, fill_box)) = found.ok_or_else(|| anyhow::anyhow!("GPUI drew no fit-tall and fill-tall pictures in the gallery's sizing rows"))?;
        let near = |a: f32, b: f32| (a - b).abs() < 1.;
        let want_w = 160. * 486. / 1018.;
        ensure!(near(fit_box.2, 240.) && near(fit_box.3, 160.), "the fit-tall box drew {fit_box:?}, not 240x160");
        ensure!(near(fit.3, 160.) && near(fit.2, want_w) && near(fit.1, fit_box.1) && near(fit.0 - fit_box.0, (240. - want_w) / 2.),
            "scaledToFit should draw the 486x1018 picture whole, {want_w}x160 centred in its 240x160 box {fit_box:?}: drew {fit:?}");
        ensure!(near(fill.2, 240.) && near(fill.3, 240. * 1018. / 486.), "scaledToFill should cover its 240x160 box {fill_box:?} at 240 wide: drew {fill:?}");
        let sizing_png = output.join("gpui-gallery-sizing.png");
        cut(window, (body.0, fit_box.1 - 12., body.2, fill_box.1 + fill_box.3 - fit_box.1 + 24.), &sizing_png, cx)?;
        // The Dock's 256 px icon, resizable and scaledToFit in frame maxWidth 64: 64x64, inside its own row.
        scroll_to(window, 0., cx)?;
        let all = window.update(cx, |c, _, _| c.controls_drawn(pane))?;
        let (dock_id, dock) = all.iter().find(|(id, _)| id.ends_with("/=dock#image")).cloned().ok_or_else(|| anyhow::anyhow!("GPUI drew no dock#image"))?;
        let node = dock_id.trim_end_matches("#image");
        let scroll = window.update(cx, |c, _, _| c.control_bounds(pane, node))?.ok_or_else(|| anyhow::anyhow!("GPUI recorded no bounds for {node}"))?;
        scroll_to(window, (scroll.1 - body.1 - 40.).max(0.), cx)?;
        for _ in 0..3 {
            draw(window, None, cx)?;
        }
        let dock = window.update(cx, |c, _, _| c.control_bounds(pane, &dock_id))?.unwrap_or(dock);
        let row = window.update(cx, |c, _, _| c.control_bounds(pane, node))?.ok_or_else(|| anyhow::anyhow!("GPUI recorded no bounds for {node}"))?;
        let dock_png = output.join("gpui-gallery-dock.png");
        cut(window, (body.0, row.1 - 40., body.2, row.3 + 80.), &dock_png, cx)?;
        ensure!(near(dock.2, 64.) && near(dock.3, 64.) && dock.1 >= row.1 - 0.5 && dock.1 + dock.3 <= row.1 + row.3 + 0.5,
            "the Dock icon, scaledToFit in frame maxWidth 64, should draw 64x64 inside its node {row:?}: drew {dock:?}");
        json!({"fit": [fit.2, fit.3], "fit_box": [fit_box.2, fit_box.3], "fill": [fill.2, fill.3], "dock": [dock.1 - row.1, dock.2, dock.3], "picture": sizing_png, "dock_picture": dock_png})
    };
    // Case 6d (wheel-kldeg.2): onGeometryChange tells the script the size its box drew at, and again when the page
    // narrows by 40 points; each box with containerRelativeFrame {horizontal, count 2, spacing 8} in a horizontal List
    // is (List width - 8) / 2 wide.
    let geometry = {
        let told = |p: &Value| -> Option<(f32, f32)> {
            let t = p["components"].as_array()?.iter().filter_map(|c| c["text"].as_str()).find_map(|t| t.strip_prefix("onGeometryChange: "))?;
            let (w, h) = t.split_once(" x ")?;
            Some((w.parse().ok()?, h.parse().ok()?))
        };
        let near = |a: f32, b: f32| (a - b).abs() < 0.5;
        let find = |suffix: &str, cx: &mut AsyncApp| -> Result<Option<(String, (f32, f32, f32, f32))>> {
            Ok(window.update(cx, |c, _, _| c.controls_drawn(pane))?.into_iter().find(|(id, _)| id.ends_with(suffix)))
        };
        scroll_to(window, 0., cx)?;
        let (_, at) = find("/=geometry-box", cx)?.ok_or_else(|| anyhow::anyhow!("GPUI drew no geometry-box in the gallery"))?;
        scroll_to(window, (at.1 - body.1 - 60.).max(0.), cx)?;
        let mut reports = vec![];
        for width in [None, Some(body.2 - 40.)] {
            window.update(cx, |c, _, cx| c.plugin_preview_width(pane, width, cx))?;
            let mut last = (None, None);
            for _ in 0..20 {
                draw(window, None, cx)?;
                let drawn = find("/=geometry-box", cx)?.map(|(_, b)| b);
                let heard = told(&preview(window, cx)?);
                last = (drawn, heard);
                if let (Some(b), Some(h)) = last && near(b.2, h.0) && near(b.3, h.1) {
                    break;
                }
            }
            let (Some(b), Some(h)) = last else { anyhow::bail!("at width {width:?} the geometry box drew {:?} and the script heard {:?}", last.0, last.1) };
            ensure!(near(b.2, h.0) && near(b.3, h.1) && near(b.3, 32.), "at width {width:?} the geometry box drew {b:?} but the script heard {h:?}");
            reports.push(json!([h.0, h.1]));
        }
        window.update(cx, |c, _, cx| c.plugin_preview_width(pane, None, cx))?;
        ensure!(reports[0] != reports[1], "narrowing the page by 40 points should report a new size: {reports:?}");
        for _ in 0..3 {
            draw(window, None, cx)?;
        }
        let (list, lb) = find("/=relative-list", cx)?.ok_or_else(|| anyhow::anyhow!("GPUI drew no relative-list in the gallery"))?;
        let boxes: Vec<(f32, f32, f32, f32)> = window.update(cx, |c, _, _| c.controls_drawn(pane))?.into_iter()
            .filter(|(id, _)| id.strip_prefix(&format!("{list}/")).is_some_and(|rest| !rest.contains(['/', '#', '@']))).map(|(_, b)| b).collect();
        let want = (lb.2 - 8.) / 2.;
        ensure!(boxes.len() == 3 && boxes.iter().all(|b| near(b.2, want)), "each box in the {} pt relative-list should be {want} wide: {boxes:?}", lb.2);
        let png = output.join("gpui-gallery-geometry.png");
        let (_, gb) = find("/=geometry-box", cx)?.ok_or_else(|| anyhow::anyhow!("GPUI drew no geometry-box in the gallery"))?;
        let top = gb.1.min(lb.1) - 40.;
        cut(window, (body.0, top, body.2, gb.1.max(lb.1) + gb.3.max(lb.3) + 20. - top), &png, cx)?;
        json!({"reports": reports, "list": lb.2, "boxes": boxes.iter().map(|b| b.2).collect::<Vec<_>>(), "picture": png})
    };
    // Case 7: every table row of the gallery is a ViewThatFits in horizontal of its columns, then
    // the same row stacked (the `fits` helper). Those that choose the columns at the pane's width
    // stack at 420 points, which their fixed column widths alone pass.
    scroll_to(window, 0., cx)?;
    let outermost = |id: &str| id.rsplit('/').skip(1).all(|s| !s.starts_with("ViewThatFits"));
    for _ in 0..3 {
        draw(window, None, cx)?;
    }
    let wide = preview(window, cx)?["fits"].clone();
    let fit_rows: Vec<String> = wide.as_object().into_iter().flatten().filter(|(id, f)| outermost(id) && f["choice"] == 0).map(|(id, _)| id.clone()).collect();
    ensure!(!fit_rows.is_empty(), "at the pane's width ({} points) no table row of the GPUI gallery chose its columns: {wide}", body.2);
    ensure!(window.update(cx, |c, _, cx| c.plugin_preview_width(pane, Some(420.), cx))?, "the gallery is not previewed");
    for _ in 0..3 {
        draw(window, None, cx)?;
    }
    let narrow = preview(window, cx)?["fits"].clone();
    let unstacked: Vec<(String, Value)> = fit_rows.iter().filter(|id| !(narrow[id.as_str()]["choice"] == 1 && narrow[id.as_str()]["width"].as_f64().is_some_and(|w| w <= 420.5)))
        .map(|id| (id.clone(), narrow[id.as_str()].clone())).collect();
    let fits_png = output.join("gpui-gallery-fits-420.png");
    cut(window, body, &fits_png, cx)?;
    window.update(cx, |c, _, cx| c.plugin_preview_width(pane, None, cx))?;
    draw(window, None, cx)?;
    ensure!(unstacked.is_empty(), "drawn at 420 points every table row should stack: {} of {} did not, first {:?}", unstacked.len(), fit_rows.len(), unstacked.first());
    // Case 8 (wheel-4d1o.9): a click on the ColorPicker's well points the colour panel at it
    // showing #3478F6, and a colour set on the panel reaches the node through the panel's own
    // target and action as uppercase #RRGGBB; a press on the ShareLink builds the share picker
    // with its item as a URL.
    let drawn_of = |kind: &str, tag: &str, cx: &mut AsyncApp| -> Result<String> {
        for (id, ..) in ours.iter().filter(|(_, k, _)| k == kind) {
            if drawn_copy(window, &format!("{id}{tag}"), cx)? {
                return Ok(id.clone());
            }
        }
        anyhow::bail!("GPUI drew none of the gallery's {kind}s")
    };
    let press_shown = |id: &str, cx: &mut AsyncApp| -> Result<()> {
        scroll_to(window, 0., cx)?;
        let at = window.update(cx, |c, _, _| c.control_bounds(pane, id))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {id}"))?;
        scroll_to(window, (at.1 - body.1 - 40.).max(0.), cx)?;
        press_recorded(window, pane, id, cx)
    };
    scroll_to(window, 0., cx)?;
    let color = drawn_of("ColorPicker", "#well", cx)?;
    press_shown(&format!("{color}#well"), cx)?;
    let opened = preview(window, cx)?["color_panel"].clone();
    ensure!(opened["component"] == color.as_str() && opened["open"] == true && opened["color"] == "#3478F6" && opened["shows_alpha"] == true,
        "a click on {color}'s well should open the colour panel on it showing #3478F6 with opacity: {opened}");
    let sent = plugin_op(window, pane, json!({"action": "color_panel", "value": "#ff6b35"}), cx)?;
    ensure!(sent["ok"] == true, "the colour panel refused #ff6b35: {sent}");
    let mut picked = Value::Null;
    for _ in 0..50 {
        pump(connection, 50, layouts, window, cx).await?;
        draw(window, None, cx)?;
        picked = preview(window, cx)?["color_panel"].clone();
        if picked["value"] == "#FF6B35" {
            break;
        }
    }
    ensure!(picked["value"] == "#FF6B35" && picked["color"] == "#FF6B35", "#ff6b35 set on the colour panel should write #FF6B35 to {color}: {picked}");
    scroll_to(window, 0., cx)?;
    let share = drawn_of("ShareLink", "", cx)?;
    press_shown(&share, cx)?;
    let shared = preview(window, cx)?["share"].clone();
    ensure!(shared["component"] == share.as_str() && shared["items"] == json!([{"url": "https://apple.com"}]),
        "a press on {share} should build the share picker with the URL https://apple.com: {shared}");
    scroll_to(window, 0., cx)?;
    // Case 9 (wheel-4d1o.9): the "date and time" DateTimeInput (2026-11-06T14:30:00) edits as
    // NSDatePicker does: a click on its day segment selects it and gives it the keyboard, Up
    // steps the day to the 7th; a click on the hour segment and a typed 9 make it 9 PM, since
    // an en_US NSDatePicker's typed hour keeps AM or PM.
    let dates = preview(window, cx)?["dates"].clone();
    let mut date = None;
    for (id, d) in dates.as_object().into_iter().flatten() {
        if d["value"] == "2026-11-06T14:30:00" && d["segments"].as_array().is_some_and(|s| s.len() == 6) && drawn_copy(window, &format!("{id}#day"), cx)? {
            date = Some(id.clone());
            break;
        }
    }
    let date = date.ok_or_else(|| anyhow::anyhow!("GPUI drew no date-and-time DateTimeInput valued 2026-11-06T14:30:00: {dates}"))?;
    let date_now = |cx: &mut AsyncApp| -> Result<Value> { Ok(preview(window, cx)?["dates"][&date].clone()) };
    press_shown(&format!("{date}#day"), cx)?;
    let selected = date_now(cx)?;
    ensure!(selected["segment"] == "day" && selected["keyboard"] == true, "a click on {date}'s day should select it and give it the keyboard: {selected}");
    press(window, &[chord("up")], cx)?;
    let stepped = date_now(cx)?;
    ensure!(stepped["value"] == "2026-11-07T14:30:00", "Up on {date}'s day should write 2026-11-07T14:30:00: {stepped}");
    press_shown(&format!("{date}#hour"), cx)?;
    press(window, &[chord("9")], cx)?;
    let typed = date_now(cx)?;
    ensure!(typed["segment"] == "hour" && typed["value"] == "2026-11-07T21:30:00", "9 typed into {date}'s hour of 2:30 PM should write 2026-11-07T21:30:00: {typed}");
    scroll_to(window, 0., cx)?;
    // Case 10 (wheel-4d1o.9): the "horizontal" HSplitView (left, right) drags as NSSplitView's
    // does: its divider, pressed and dragged 40 points right through the window's own mouse
    // dispatch, makes the left part 40 points wider and the right 40 narrower; dragged far left,
    // the left part stops at its minimum, 0 for a Text with no frame, as SwiftUI's does.
    let split = drawn_of("HSplitView", "#divider0", cx)?;
    let at = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{split}#divider0")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {split}#divider0"))?;
    scroll_to(window, (at.1 - body.1 - 40.).max(0.), cx)?;
    let split_parts = |cx: &mut AsyncApp| -> Result<[(f32, f32, f32, f32); 3]> {
        draw(window, None, cx)?;
        let get = |tag: &str, cx: &mut AsyncApp| window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{split}#{tag}")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {split}#{tag}"));
        Ok([get("part0", cx)?, get("part1", cx)?, get("divider0", cx)?])
    };
    let drag_divider = |to: f32, cx: &mut AsyncApp| -> Result<()> {
        let [.., d] = split_parts(cx)?;
        let (x, y) = (d.0 + d.2 / 2., d.1 + d.3 / 2.);
        let at = |x: f32| gpui::point(gpui::px(x), gpui::px(y));
        let step = if to > x { 3. } else { -3. };
        for (kind, x, pressed) in [("move", x, false), ("down", x, false), ("move", x + step, true), ("move", to, true), ("up", to, false)] {
            gpui_input(window.into(), mouse(kind, at(x), pressed), cx)?;
            draw(window, None, cx)?;
        }
        Ok(())
    };
    let [left0, right0, divider0] = split_parts(cx)?;
    ensure!(left0.2 > 60. && (left0.2 - right0.2).abs() <= 1., "{split}'s parts should start in equal shares: left {left0:?} right {right0:?}");
    drag_divider(divider0.0 + divider0.2 / 2. + 40., cx)?;
    let [left1, right1, _] = split_parts(cx)?;
    ensure!((left1.2 - left0.2 - 40.).abs() <= 1. && (right0.2 - right1.2 - 40.).abs() <= 1.,
        "dragging {split}'s divider 40 points right should make the left part 40 wider and the right 40 narrower: left {} to {}, right {} to {}", left0.2, left1.2, right0.2, right1.2);
    drag_divider(body.0 - 200., cx)?;
    let [left2, right2, _] = split_parts(cx)?;
    ensure!(left2.2 <= 0.5 && (right2.2 - (left0.2 + right0.2)).abs() <= 1.,
        "dragging {split}'s divider far left should stop the left part at its minimum of 0: left {} right {}", left2.2, right2.2);
    scroll_to(window, 0., cx)?;
    // Case 11 (wheel-4d1o.14): of the "two in a Column" Sliders (Bass 2, Treble 8), Bass dragged
    // across its track through the window's own mouse dispatch moves to near its maximum, and
    // every other Slider keeps its value: GPUI hands a drag-move to every Slider's listener.
    let sliders = |cx: &mut AsyncApp| -> Result<serde_json::Map<String, Value>> {
        Ok(preview(window, cx)?["sliders"].as_object().cloned().unwrap_or_default())
    };
    let before = sliders(cx)?;
    let bass = before.iter().filter(|(_, v)| v.as_f64() == Some(2.)).map(|(id, _)| id.clone())
        .find(|id| drawn_copy(window, &format!("{id}#track"), cx).unwrap_or(false))
        .ok_or_else(|| anyhow::anyhow!("GPUI drew no Bass Slider (value 2): {before:?}"))?;
    let treble_drawn = before.iter().filter(|(_, v)| v.as_f64() == Some(8.))
        .any(|(id, _)| drawn_copy(window, &format!("{id}#track"), cx).unwrap_or(false));
    ensure!(treble_drawn, "GPUI drew no Treble Slider (value 8) beside {bass}: {before:?}");
    let track = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{bass}#track")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {bass}#track"))?;
    scroll_to(window, (track.1 - body.1 - 40.).max(0.), cx)?;
    draw(window, None, cx)?;
    let track = window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{bass}#track")))?.ok_or_else(|| anyhow::anyhow!("GPUI drew no {bass}#track"))?;
    let y = track.1 + track.3 / 2.;
    let at = |x: f32| gpui::point(gpui::px(x), gpui::px(y));
    let (from, to) = (track.0 + track.2 * 0.2, track.0 + track.2 * 0.9);
    for (kind, x, pressed) in [("move", from, false), ("down", from, false), ("move", from + 3., true), ("move", to, true), ("up", to, false)] {
        gpui_input(window.into(), mouse(kind, at(x), pressed), cx)?;
        draw(window, None, cx)?;
    }
    let after = sliders(cx)?;
    let dragged = after.get(&bass).and_then(Value::as_f64).unwrap_or(f64::NAN);
    ensure!((dragged - 9.).abs() <= 0.5, "Bass ({bass}) dragged to 90% of its track should read about 9: {dragged}");
    let moved: Vec<_> = after.iter().filter(|(id, v)| **id != bass && before.get(*id) != Some(*v)).collect();
    ensure!(moved.is_empty(), "dragging {bass} moved other Sliders too: {moved:?} (before {before:?})");
    scroll_to(window, 0., cx)?;
    // Case 4: `wheel pane reload` runs the script from the top.
    let restarts = preview(window, cx)?["restarts"].as_u64().unwrap_or(0);
    let (ok, _, err) = run_pumped(&["pane", "reload", pane], connection, layouts, window, cx).await?;
    ensure!(ok, "pane reload: {err}");
    let mut reloaded = Value::Null;
    for _ in 0..100 {
        pump(connection, 100, layouts, window, cx).await?;
        reloaded = preview(window, cx)?;
        // `restart` counts at once; the script runs again only when the new source has loaded.
        if reloaded["restarts"].as_u64().unwrap_or(0) > restarts && reloaded["running"] == true && reloaded["error"].is_null() && !plugin_entries(&reloaded).is_empty() {
            break;
        }
    }
    ensure!(reloaded["restarts"].as_u64().unwrap_or(0) > restarts && reloaded["running"] == true && reloaded["error"].is_null(), "the reload did not restart GPUI's script: {} error {}", reloaded["restarts"], reloaded["error"]);
    window.update(cx, |c, _, _| c.end_plugin(pane))?;
    draw(window, None, cx)?;
    eprintln!("wheel-gpui: the gallery in GPUI: {} components, {pages} pages, {} classes", ours.len(), classes.len());
    Ok(json!({"components": ours.len(), "pages": pages, "classes": classes, "field": field, "pressed": pressed, "focus": focus, "keys": keys, "taps": tapping, "gestures": gestures, "field_focus": field_focus, "sizing": sizing, "geometry": geometry, "restarts": reloaded["restarts"],
        "sorted": {"table": viewed, "by_title": sorted, "page_sorted": paged}, "modal": {"id": modal, "trigger": trigger, "sheet": sheet_png, "half": half},
        "fits": {"rows": fit_rows.len(), "pane_width": body.2, "at_420": fits_png},
        "color_picker": {"id": color, "opened": opened, "picked": picked}, "share_link": {"id": share, "picker": shared},
        "date_time_input": {"id": date, "stepped": stepped, "typed": typed}, "sliders": {"dragged": bass, "to": dragged}}))
}

/// The fixture's `dialogs` pane drawn by GPUI (wheel-4d1o.3), whose script owns what SwiftUI
/// leaves to the page. Show alert and Show dialog, pressed where GPUI drew them, present the
/// Alert and the ConfirmationDialog over the page; each one's first button, pressed where GPUI
/// drew it, raises its own action and then dismissAction, and the script's state reads that
/// button chosen and the dialog no longer presented. On its Table, a click raises selectAction
/// with that row alone, a ⌘-click adds a row, and a double click raises rowAction with the row;
/// with the Table holding the keyboard, Return raises rowAction and Escape clears the selection.
async fn dialogs_in_gpui(connection: &mut Connection, layouts: &mut usize, window: ClientWindow, output: &std::path::Path, pane: &str, cx: &mut AsyncApp) -> Result<Value> {
    ensure!(window.update(cx, |c, _, _| c.preview_plugin(pane))?, "preview_plugin found no plugin pane {pane}");
    let ours = plugin_settled(connection, layouts, window, pane, "dialogs", cx).await?;
    let body = plugin_body(window, pane, cx)?;
    let find = |kind: &str, text: Option<&str>| ours.iter().find(|(_, k, t)| k == kind && text.is_none_or(|text| t == text)).map(|(id, ..)| id.clone())
        .ok_or_else(|| anyhow::anyhow!("the dialogs pane has no {kind} {text:?}"));
    let mut dialogs = vec![];
    for (show, kind, which, chose) in [("Show alert", "Alert", "alert", "delete"), ("Show dialog", "ConfirmationDialog", "dialog", "discard")] {
        let (label, node) = (find("Text", Some(show))?, find(kind, None)?);
        let card_of = |window: ClientWindow, cx: &mut AsyncApp| window.update(cx, |c, _, _| c.control_bounds(pane, &format!("{node}#card")));
        press_recorded(window, pane, &label, cx)?;
        let (st, card) = (plugin_preview_state(window, pane, cx)?, card_of(window, cx)?);
        ensure!(st[which] == true && card.is_some(), "pressing {show} should present the {kind} {node}: state {st}, card {card:?}");
        let png = output.join(format!("gpui-dialogs-{which}.png"));
        cut_picture(window, body, card.unwrap(), &png, cx)?;
        press_recorded(window, pane, &format!("{node}#button0"), cx)?;
        let (st, left) = (plugin_preview_state(window, pane, cx)?, card_of(window, cx)?);
        ensure!(st[which] == false && st["chose"] == chose && left.is_none(), "the {kind}'s first button should raise its action ({chose}) and then dismissAction: state {st}, card {left:?}");
        dialogs.push(json!({"node": node, "chose": st["chose"], "picture": png}));
    }
    let table = find("Table", None)?;
    // A click, a ⌘-click, a shift-click from row a, a click on empty ground ("" row), then a double click.
    let steps = [("b", 1, false, false, "selected", json!(["b"])), ("c", 1, true, false, "selected", json!(["b", "c"])), ("a", 1, false, false, "selected", json!(["a"])), ("c", 1, false, true, "selected", json!(["a", "b", "c"])), ("", 1, false, false, "selected", json!([])), ("c", 2, false, false, "opened", json!("c"))];
    for (row, clicks, toggle, range, key, want) in steps {
        window.update(cx, |c, _, cx| c.plugin_table_click(pane, &table, row, clicks, toggle, range, cx))?;
        draw(window, None, cx)?;
        let st = plugin_preview_state(window, pane, cx)?;
        let what = match (clicks, toggle, range, row) { (2, ..) => "a double click", (_, true, ..) => "a ⌘-click", (_, _, true, _) => "a shift-click", (.., "") => "a click on empty ground", _ => "a click" };
        // Luau has one table type, so an empty list may come back as an empty object.
        ensure!(st[key] == want || (want == json!([]) && st[key] == json!({})), "{what} on row {row:?} of {table} should leave {key} {want}: state {st}");
    }
    // The clicked Table holds the keyboard (wheel-9yu6.6): Return opens its selected row as a
    // double click does, and Escape clears the selection the page owns.
    window.update(cx, |c, _, cx| c.plugin_table_click(pane, &table, "b", 1, false, false, cx))?;
    for (key, field, want) in [("enter", "opened", json!("b")), ("escape", "selected", json!([]))] {
        press(window, &[chord(key)], cx)?;
        let st = plugin_preview_state(window, pane, cx)?;
        ensure!(st[field] == want || (want == json!([]) && st[field] == json!({})), "{key} with row b of {table} selected should leave {field} {want}: state {st}");
    }
    let st = plugin_preview_state(window, pane, cx)?;
    window.update(cx, |c, _, _| c.end_plugin(pane))?;
    draw(window, None, cx)?;
    eprintln!("wheel-gpui: the dialogs pane in GPUI: {dialogs:?}; table state {st}");
    Ok(json!({"components": ours.len(), "dialogs": dialogs, "table": table, "selected": st["selected"], "opened": st["opened"]}))
}

/// The command palette, key bindings, the shortcut sheet and ⌘W.
/// Every one-line field the client draws is a text input: each opened as its control opens it,
/// emptied with ⌘A Backspace, given the pasteboard with ⌘V, and copied back with ⌘A ⌘C; Esc
/// closes it. Keys go through the window's own dispatch, as typed keys do.
async fn text_fields(run: Run, native_panes: Vec<(String, String)>, agent_pane: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    use wheel_gpui::{settings::{Layer, Tab, Topic}, view::SettingsEdit};
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let browser = native_panes.iter().find(|p| p.1 == "browser").map(|p| p.0.clone()).ok_or_else(|| anyhow::anyhow!("the fixture has no browser pane"))?;
    let space = window.update(cx, |c, _, _| c.space_id().map(str::to_owned))?.ok_or_else(|| anyhow::anyhow!("the window shows no space"))?;
    let open: Vec<(&str, Box<dyn Fn(&mut Client, &mut gpui::Context<Client>)>)> = vec![
        ("Address", Box::new(move |c, _| c.browser_press(&browser, wheel_gpui::browser::Press::Edit))),
        ("SpaceName", Box::new({ let space = space.clone(); move |c, _| c.begin_rename(&space) })),
        ("WindowName", Box::new(|c, _| c.begin_window_rename())),
        ("CommandSearch", Box::new(|c, _| c.open_command_palette(wheel_gpui::command_palette::Mode::Root))),
        ("ConversationSearch", Box::new(move |c, _| { c.open_conversations(&agent_pane); })),
        ("ProcessFilter", Box::new({ let space = space.clone(); move |c, _| c.open_processes(&space) })),
        // The Chat tab draws a search field; the General tab has none, so a search opened there is never drawn.
        ("SettingsSearch", Box::new(|c, _| { c.open_settings(); c.settings_tab(Tab::Chat); c.settings_edit = Some(SettingsEdit::Search(Topic::Chat)); })),
        ("SettingValue", Box::new(|c, _| { c.open_settings(); c.settings_tab(Tab::General); let f = c.settings.field(Layer::Global, "browser.homepage"); c.edit_setting(f); })),
        ("ShortcutFilter", Box::new(|c, _| { c.open_settings(); c.settings_tab(Tab::General); c.settings_edit = Some(SettingsEdit::Shortcut(0)); })),
    ];
    let mut report = Vec::new();
    for (name, opener) in open {
        window.update(cx, |c, _, cx| opener(c, cx))?;
        let any = if name.starts_with("Setting") || name == "ShortcutFilter" { settings_handle(window, cx)? } else { window.into() };
        draw_handle(any, (name == "ShortcutFilter").then(|| output.join("client-shortcut-list.png")), cx)?;
        let fields = window.update(cx, |c, _, _| c.fields_json())?;
        ensure!(fields[0]["field"].as_str().is_some_and(|f| f.starts_with(name)), "opening {name} left the fields {fields}");
        let pasted = format!("pasted into {name}");
        window.update(cx, |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(pasted.clone())))?;
        press_handle(any, &["cmd-a", "backspace", "cmd-v"].map(chord), cx)?;
        let after_paste = window.update(cx, |c, _, _| c.fields_json())?[0]["text"].as_str().unwrap_or_default().to_owned();
        window.update(cx, |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("nothing copied yet".into())))?;
        press_handle(any, &["cmd-a", "cmd-c"].map(chord), cx)?;
        let copied = window.update(cx, |_, _, cx| cx.read_from_clipboard().and_then(|c| c.text()))?.unwrap_or_default();
        // Edit › Paste, the action a hardware ⌘V reaches through the main menu.
        let menu_pasted = format!("menu paste into {name}");
        window.update(cx, |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(menu_pasted.clone())))?;
        press_handle(any, &["cmd-a", "backspace"].map(chord), cx)?;
        any.update(cx, |_, window, cx| window.dispatch_action(Box::new(wheel_gpui::main_menu::Paste), cx))?;
        draw_handle(any, None, cx)?;
        let after_menu = window.update(cx, |c, _, _| c.fields_json())?[0]["text"].as_str().unwrap_or_default().to_owned();
        if after_menu != menu_pasted {
            anyhow::bail!("Edit › Paste in {name} left {after_menu:?}, wanted {menu_pasted:?}; open fields {fields}");
        }
        draw_handle(any, Some(output.join(format!("client-field-{name}.png"))), cx)?;
        press_handle(any, &[chord("escape")], cx)?;
        // Command search clears its text on the first Esc and closes on the second.
        if name == "CommandSearch" {
            draw_handle(any, None, cx)?;
            press_handle(any, &[chord("escape")], cx)?;
        }
        if name == "SettingValue" || name == "SettingsSearch" || name == "ShortcutFilter" {
            window.update(cx, |c, _, _| { c.settings_edit = None; c.close_settings(); })?;
            draw(window, None, cx)?;
        }
        let left = window.update(cx, |c, _, _| c.fields_json())?;
        report.push(json!({"field": name, "after_paste": after_paste, "copied": copied, "open_after_escape": left}));
        ensure!(after_paste == pasted, "⌘V in {name} left {after_paste:?}, wanted {pasted:?}");
        ensure!(copied == pasted, "⌘A ⌘C in {name} copied {copied:?}, wanted {pasted:?}");
        ensure!(left.as_array().is_some_and(Vec::is_empty), "Esc left {name} open: {left}");
    }
    // Keys typed between ⌘K and the next frame, while the agent's composer still holds the
    // keyboard, go into the palette's search in order, and none into the composer.
    let agent_name = std::env::var("WHEEL_CLIENT_AGENT")?;
    draw(window, None, cx)?;
    let composer = window.update(cx, |c, _, _| c.control_bounds(&agent_name, "composer"))?.ok_or_else(|| anyhow::anyhow!("no composer drawn"))?;
    let p = [f64::from(composer.0 + composer.2 / 2.), f64::from(composer.1 + composer.3 / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":p}));
    native.call(json!({"op":"post_mouse","kind":"up","point":p}));
    tick(cx, 300).await;
    draw(window, None, cx)?;
    let any: gpui::AnyWindowHandle = window.into();
    let composer_holds = any.update(cx, |_, window, cx| wheel_gpui::view::ClientWindow::client_of(window, cx).and_then(|c| c.read(cx).focused_input(window, cx).map(|i| !c.read(cx).is_field_input(&i))))?;
    ensure!(composer_holds == Some(true), "a press on the composer left the keyboard on {composer_holds:?} (Some(true) is the composer)");
    let draft_before = any.update(cx, |_, window, cx| wheel_gpui::view::ClientWindow::client_of(window, cx).and_then(|c| c.read(cx).focused_input(window, cx)).map(|i| i.read(cx).value().to_string()))?;
    window.update(cx, |c, _, _| c.open_command_palette(wheel_gpui::command_palette::Mode::Root))?;
    any.update(cx, |_, window, cx| for k in ["a", "b", "c"] { window.dispatch_keystroke(chord(k), cx); })?;
    draw(window, None, cx)?;
    draw(window, None, cx)?;
    let early = window.update(cx, |c, _, _| c.command_palette.as_ref().map(|p| p.query.clone()))?;
    press(window, &[chord("escape")], cx)?;
    window.update(cx, |c, _, _| c.close_command_palette())?;
    draw(window, None, cx)?;
    let draft_after = any.update(cx, |_, window, cx| wheel_gpui::view::ClientWindow::client_of(window, cx).and_then(|c| c.read(cx).focused_input(window, cx)).map(|i| i.read(cx).value().to_string()))?;
    report.push(json!({"field": "CommandSearch typed before its frame", "query": early, "draft_before": draft_before, "draft_after": draft_after}));
    ensure!(early.as_deref() == Some("abc"), "keys typed as ⌘K opened the palette over the composer left its search {early:?}, wanted \"abc\"");
    ensure!(draft_after == draft_before, "keys typed as ⌘K opened the palette reached the composer: {draft_before:?} -> {draft_after:?}");
    Ok((Run { connection, layouts, window, native, markers, output }, json!(report)))
}

async fn command_palette(run: Run, cli_path: String, terms: Vec<&String>, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // The command palette, the key bindings and the shortcut sheet (CommandActions.swift,
    // KeyBindings.swift, ShortcutSheet.swift): a bound key pressed while a terminal holds the
    // keyboard runs its action; the palette lists the verbs and the actions and runs
    // them; the `keybind` setting moves a key; ⌘/ shows the sheet;
    // ⌘W on a shell asks first.
    let leaves = |cx: &mut AsyncApp| window.update(cx, |c, _, _| c.scene().0.into_iter().map(|p| (p.leaf.id, p.leaf.kind)).collect::<Vec<_>>());
    let post = |native: &Native, ch: char, command: bool| native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch),"command":command}));
    let config = |args: &[&str]| -> Result<std::process::Output> {
        Ok(std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "config"]).args(args).output()?)
    };
    // The terminal takes the keyboard by a click; ⌘K reaches Wheel's keymap before the terminal's own keys.
    let term_rect = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| &p.leaf.id == terms[0]).map(|p| p.rect))?.ok_or_else(|| anyhow::anyhow!("no terminal pane"))?;
    let term_body = [f64::from(term_rect.x + term_rect.w / 2.), f64::from(term_rect.y + term_rect.h / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":term_body}));
    native.call(json!({"op":"post_mouse","kind":"up","point":term_body}));
    tick(cx, 200).await;
    draw(window, None, cx)?;
    let routed_before = client_state(window, cx)?;
    ensure!(routed_before["panes"][terms[0].as_str()]["terminal"]["focused"] == true, "clicking the terminal did not give it the keyboard: {}", routed_before["panes"][terms[0].as_str()]["terminal"]);
    let panes_before = leaves(cx)?;
    post(&native, 'k', true);
    let mut root_rows = None;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        root_rows = window.update(cx, |c, _, _| c.command_palette.as_ref().map(|p| p.rows.iter().map(|r| r.id()).collect::<Vec<_>>()))?;
        if root_rows.is_some() {
            break;
        }
    }
    let actions_so_far = window.update(cx, |c, _, _| c.actions_log.clone())?;
    let root_rows = root_rows.ok_or_else(|| anyhow::anyhow!("⌘K in a terminal opened no command palette; actions {actions_so_far:?}"))?;
    // The space's artifacts arrive with `artifacts`, after the palette opened.
    let mut root_rows = root_rows;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        root_rows = window.update(cx, |c, _, _| c.command_palette.as_ref().map(|p| p.rows.iter().map(|r| r.id()).collect::<Vec<_>>()).unwrap_or_default())?;
        if root_rows.iter().any(|r| r == "verb:showArtifact") {
            break;
        }
    }
    for want in ["verb:switchSpace", "verb:goToPane", "verb:closePane", "verb:newPane", "verb:changePaneType", "verb:showArtifact", "action:new-space", "action:close-pane", "action:command-palette", "action:shortcuts", "action:focus-next"] {
        ensure!(root_rows.iter().any(|r| r == want), "the palette's root list lacks {want}: {root_rows:?}");
    }
    for ch in "split r".chars() {
        post(&native, ch, false);
        tick(cx, 30).await;
    }
    draw(window, None, cx)?;
    let (query, filtered) = window.update(cx, |c, _, _| c.command_palette.as_ref().map(|p| (p.query.clone(), p.rows.iter().map(|r| r.id()).collect::<Vec<_>>())).unwrap_or_default())?;
    ensure!(query == "split r" && filtered.first().map(String::as_str) == Some("action:split-right"), "typing `split r` left query {query:?} and rows {filtered:?}");
    draw(window, Some(output.join("client-command-palette.png")), cx)?;
    native.call(json!({"op":"post_key","text":"\r","code":36}));
    let mut after_split = panes_before.clone();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        after_split = leaves(cx)?;
        if after_split.len() == panes_before.len() + 1 {
            break;
        }
    }
    ensure!(after_split.len() == panes_before.len() + 1, "Split Right from the palette made no pane: {panes_before:?} -> {after_split:?}");
    ensure!(window.update(cx, |c, _, _| c.command_palette.is_none())?, "the palette stayed open after running an action");
    let split_pane = after_split.iter().find(|p| !panes_before.iter().any(|b| b.0 == p.0)).map(|p| p.0.clone()).unwrap();
    // The shortcut sheet: ⌘/ opens it with the keymap's keys, Esc closes it.
    post(&native, '/', true);
    let mut sheet = None;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        sheet = window.update(cx, |c, _, _| c.shortcuts_open.then(|| c.shortcut_sheet()))?;
        if sheet.is_some() {
            break;
        }
    }
    let sheet = sheet.ok_or_else(|| anyhow::anyhow!("⌘/ opened no shortcut sheet"))?;
    ensure!(sheet[0].0 == "Panes" && sheet[0].1[0].keys == "⌘D" && sheet.iter().any(|g| g.0 == "Spaces" && g.1.iter().any(|r| r.id == "space-1" && r.keys == "⌘1")), "the sheet lists {:?}", sheet.iter().map(|g| (g.0, g.1.len())).collect::<Vec<_>>());
    draw(window, Some(output.join("client-shortcuts.png")), cx)?;
    native.call(json!({"op":"post_key","text":"\u{1b}","code":53}));
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if !window.update(cx, |c, _, _| c.shortcuts_open)? {
            break;
        }
    }
    ensure!(!window.update(cx, |c, _, _| c.shortcuts_open)?, "Esc left the shortcut sheet open");
    // The `keybind` setting moves Split Right to ⌘E: the keymap, the sheet and the key follow.
    let set = config(&["set", "keybind", "cmd+e=split-right", "--machine"])?;
    ensure!(set.status.success(), "config set keybind failed: {}{}", String::from_utf8_lossy(&set.stdout), String::from_utf8_lossy(&set.stderr));
    let mut moved_key = String::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        moved_key = window.update(cx, |c, _, _| c.keymap.symbol("split-right"))?;
        if moved_key == "⌘E" {
            break;
        }
    }
    ensure!(moved_key == "⌘E", "after `keybind = cmd+e=split-right` Split Right is bound to {moved_key:?}");
    ensure!(window.update(cx, |c, _, _| c.keymap.action(&wheel_gpui::keymap::KeyChord::parse("cmd+d").unwrap()).map(str::to_owned))? == None, "⌘D is still bound after the setting moved it");
    // The empty pane the first split made has the keyboard; ⌘E splits it.
    let empty_rect = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| p.leaf.id == split_pane).map(|p| p.rect))?.ok_or_else(|| anyhow::anyhow!("the split pane left"))?;
    let empty_body = empty_body_point(empty_rect);
    native.call(json!({"op":"post_mouse","kind":"down","point":empty_body}));
    native.call(json!({"op":"post_mouse","kind":"up","point":empty_body}));
    tick(cx, 200).await;
    draw(window, None, cx)?;
    post(&native, 'e', true);
    let mut after_rebind = after_split.clone();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        after_rebind = leaves(cx)?;
        if after_rebind.len() == after_split.len() + 1 {
            break;
        }
    }
    ensure!(after_rebind.len() == after_split.len() + 1, "⌘E after the rebind split nothing: {after_split:?} -> {after_rebind:?}; actions {:?}", window.update(cx, |c, _, _| c.actions_log.clone())?);
    // The menu bar: the Wheel menu's About, Settings… and Quit, File, Edit, View and Window, and
    // View › Split Right labelled with the key the setting moved it to.
    let mut menu = serde_json::Value::Null;
    for _ in 0..50 {
        draw(window, None, cx)?;
        tick(cx, 50).await;
        menu = wheel_gpui::appkit::main_menu();
        if menu.to_string().contains("Split Right\\t⌘E") {
            break;
        }
    }
    let titles: Vec<&str> = menu.as_array().into_iter().flatten().filter_map(|m| m["title"].as_str()).collect();
    ensure!(titles == ["Wheel", "File", "Edit", "View", "Window"], "the menu bar holds {titles:?}");
    let items = |title: &str| menu.as_array().into_iter().flatten().find(|m| m["title"] == title).map(|m| m["items"].clone()).unwrap_or_default();
    let app_items = items("Wheel").to_string();
    ensure!(["About Wheel", "Settings…\\t⌘,", "Services", "Hide Wheel\\t⌘H", "Quit Wheel\\t⌘Q"].iter().all(|i| app_items.contains(i)), "the Wheel menu holds {app_items}");
    ensure!(items("File").to_string().contains("New Session\\t⌘N"), "the File menu holds {}", items("File"));
    ensure!(items("View").to_string().contains("Split Right\\t⌘E"), "after the rebind View holds {}", items("View"));
    // View › Split Right, dispatched as GPUI's app delegate dispatches a menu pick, splits the focused pane.
    window.update(cx, |_, w, cx| w.dispatch_action(Box::new(wheel_gpui::main_menu::SplitRight), cx))?;
    let mut after_menu = after_rebind.clone();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        after_menu = leaves(cx)?;
        if after_menu.len() == after_rebind.len() + 1 {
            break;
        }
    }
    ensure!(after_menu.len() == after_rebind.len() + 1, "View › Split Right split nothing: {after_rebind:?} -> {after_menu:?}; actions {:?}", window.update(cx, |c, _, _| c.actions_log.clone())?);
    let after_rebind = after_menu;
    let unset = config(&["unset", "keybind", "--machine"])?;
    ensure!(unset.status.success(), "config unset keybind failed: {}", String::from_utf8_lossy(&unset.stderr));
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.keymap.symbol("split-right"))? == "⌘D" {
            break;
        }
    }
    ensure!(window.update(cx, |c, _, _| c.keymap.symbol("split-right"))? == "⌘D", "unsetting keybind did not bring ⌘D back");
    // ⌘W closes the focused empty pane with no question; on a shell running a program it asks,
    // and Esc declines.
    let focused_now = window.update(cx, |c, _, _| c.focus.current.clone())?;
    post(&native, 'w', true);
    let mut after_close = after_rebind.clone();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        after_close = leaves(cx)?;
        if after_close.len() == after_rebind.len() - 1 {
            break;
        }
    }
    ensure!(after_close.len() == after_rebind.len() - 1 && window.update(cx, |c, _, _| c.confirmation.is_none())?, "⌘W on empty pane {focused_now:?} closed nothing: {after_rebind:?} -> {after_close:?}");
    // The splits moved the terminal: click where it is now.
    draw(window, None, cx)?;
    let term_rect = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| &p.leaf.id == terms[0]).map(|p| p.rect))?.ok_or_else(|| anyhow::anyhow!("the terminal pane left"))?;
    let term_body = [f64::from(term_rect.x + term_rect.w / 2.), f64::from(term_rect.y + term_rect.h / 2.)];
    native.call(json!({"op":"post_mouse","kind":"down","point":term_body}));
    native.call(json!({"op":"post_mouse","kind":"up","point":term_body}));
    tick(cx, 200).await;
    draw(window, None, cx)?;
    until_state(&mut connection, &mut layouts, window, "the terminal taking the keyboard again", |s| s["panes"][terms[0].as_str()]["terminal"]["focused"] == true, cx).await?;
    // The fixture's terminal runs a `read` loop, which is the shell itself and nothing a close would stop: Ctrl-C
    // ends it, and the shell, echoing again, starts a real `sleep`. This is the terminal's last use; ⌘W closes it.
    route(window, "/term/type", &[("pane", terms[0].as_str()), ("text", "\u{3}")], "", cx).await?;
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    route(window, "/term/type", &[("pane", terms[0].as_str()), ("text", "stty echo; sleep 601\r")], "", cx).await?;
    let mut typed = String::new();
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        typed = viewport(&client_state(window, cx)?, terms[0]);
        if typed.replace('\n', "").contains("sleep 601") {
            break;
        }
    }
    pump(&mut connection, 500, &mut layouts, window, cx).await?;
    post(&native, 'w', true);
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if window.update(cx, |c, _, _| c.confirmation.is_some())? {
            break;
        }
    }
    let debug = (window.update(cx, |c, _, _| (c.actions_log.clone(), c.focus.current.clone(), c.keymap.symbol("close-pane")))?, client_state(window, cx)?);
    let asked = window.update(cx, |c, _, _| c.confirmation.clone())?.ok_or_else(|| anyhow::anyhow!("⌘W on a terminal asked nothing: actions {:?}, focus {:?}, close-pane key {:?}, terminal focused {:?}, its screen before ⌘W {typed:?}",
        debug.0.0, debug.0.1, debug.0.2, debug.1["panes"][terms[0].as_str()]["terminal"]["focused"]))?;
    ensure!(asked.title == "Did you mean to close this pane?" && asked.button == "Close Pane" && asked.rows.iter().any(|(_, line)| line.contains("sleep")), "the question reads {asked:?}");
    draw(window, Some(output.join("client-confirm-close.png")), cx)?;
    native.call(json!({"op":"post_key","text":"\u{1b}","code":53}));
    tick(cx, 200).await;
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    ensure!(window.update(cx, |c, _, _| c.confirmation.is_none())? && leaves(cx)?.len() == after_close.len(), "Esc did not decline the close");
    // The later sections want the shell back at its prompt.
    route(window, "/term/type", &[("pane", terms[0].as_str()), ("text", "\u{3}")], "", cx).await?;
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let commands_report = json!({"root_rows": root_rows, "split_query": query, "split_pane": split_pane,
        "sheet_groups": sheet.iter().map(|g| json!({"name": g.0, "rows": g.1.len()})).collect::<Vec<_>>(), "rebound_key": moved_key,
        "panes": {"before": panes_before.len(), "after_split": after_split.len(), "after_rebind": after_rebind.len(), "after_close": after_close.len()},
        "confirmation": {"title": asked.title, "message": asked.message, "button": asked.button}, "actions": window.update(cx, |c, _, _| c.actions_log.clone())?});
    Ok((Run { connection, layouts, window, native, markers, output }, commands_report))
}

/// The Settings window and each of its tabs.
async fn settings_window(run: Run, cli_path: String, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let post = |native: &Native, ch: char, command: bool| native.call(json!({"op":"post_key","text":ch.to_string(),"code":keycode(ch),"command":command}));
    let config = |args: &[&str]| -> Result<std::process::Output> {
        Ok(std::process::Command::new(&cli_path).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "config"]).args(args).output()?)
    };
    // The standalone Settings window: ⌘, opens it with
    // the daemon's rows; a field typed and typed_saved reaches wheeld's wheel.toml and `wheel config`
    // reads it; a write from another client (the CLI here) shows in the open window; the Chat
    // page's controls, search and toml; a project's own file; the built-ins, guidance, keys and
    // devices pages; Esc closes it.
    use wheel_gpui::settings::{Layer, Tab, Topic};
    let config_get = |key: &str, space: Option<&str>| -> Result<String> {
        let mut args = vec!["get", key];
        if let Some(space) = space {
            args.extend(["--space", space]);
        }
        let out = config(&args)?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    post(&native, ',', true);
    let mut settings_loaded = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        settings_loaded = window.update(cx, |c, _, _| c.settings_open && c.settings.loaded)?;
        if settings_loaded {
            break;
        }
    }
    ensure!(settings_loaded, "⌘, opened no Settings window or it never loaded: (open, actions) {:?}", window.update(cx, |c, _, _| (c.settings_open, c.actions_log.clone()))?);
    let settings = settings_handle(window, cx)?;
    ensure!(settings != window.into(), "Settings shares the workspace window");
    let type_text = |text: &str, cx: &mut AsyncApp| {
        let keys: Vec<_> = text.chars().map(|ch| {
            let mut key = chord("a");
            key.key = if ch == ' ' { "space".into() } else { ch.to_string() };
            key.key_char = Some(ch.to_string());
            key
        }).collect();
        press_handle(settings, &keys, cx)
    };
    press_handle(settings, &[chord("cmd-f")], cx)?;
    type_text("restore windows", cx)?;
    let fields = window.update(cx, |c, _, _| c.fields_json())?;
    ensure!(fields.as_array().is_some_and(|fields| {
        fields.iter().any(|f| f["field"] == "SettingsFilter" && f["text"] == "restore windows")
    }), "Settings search did not take keyboard input: {fields}");
    draw_handle(settings, Some(output.join("client-settings-search.png")), cx)?;
    press_handle(settings, &[chord("escape")], cx)?;
    let (tab_at_open, global_file, project_at_open, rows_per_topic) = window.update(cx, |c, _, _| {
        let per_topic: Vec<(String, usize)> = Topic::ALL.iter().map(|t| (t.title().to_owned(), c.settings.settings_in(Layer::Global, *t).len())).collect();
        (c.settings.tab, c.settings.file(Layer::Global), c.settings.project.clone(), per_topic)
    })?;
    ensure!(tab_at_open == Tab::General && global_file.as_deref().is_some_and(|f| f.ends_with(".toml")), "the window opened on {tab_at_open:?} with machine file {global_file:?}");
    ensure!(rows_per_topic.iter().all(|(_, n)| *n > 0), "a topic has no rows: {rows_per_topic:?}");
    ensure!(project_at_open.as_deref() == Some(std::env::var("WHEEL_CLIENT_SPACE")?.as_str()), "the Project tab starts on {project_at_open:?}, not the shown space");
    // The status reply filled the General page's boxes.
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.host.is_some() && c.settings.log_shipping.is_some())? {
            break;
        }
    }
    let (folder_title, logs_title, command_line_state) = window.update(cx, |c, _, _| (c.settings.host.as_ref().map(wheel_gpui::settings::folder_access_title), wheel_gpui::settings::log_shipping_title(c.settings.log_shipping.as_ref()), c.settings.command_line.state.clone()))?;
    ensure!(folder_title.is_some(), "the General page never heard wheeld's status");
    draw_settings(window, Some(output.join("client-settings-general.png")), cx)?;
    // A text field: typed, typed_saved with Return, read back by `wheel config get`.
    let homepage = window.update(cx, |c, _, _| c.settings.field(Layer::Global, "browser.homepage"))?;
    let homepage_before = config_get("browser.homepage", None)?;
    window.update(cx, |c, _, _| c.edit_setting(homepage.clone()))?;
    type_text("https://typed.test", cx)?;
    draw(window, None, cx)?;
    let (typed_text, typed_dirty) = window.update(cx, |c, _, _| (c.settings.text(&homepage), c.settings.dirty(&homepage)))?;
    ensure!(typed_text == "https://typed.test" && typed_dirty, "typing into the field left {typed_text:?} (dirty {typed_dirty})");
    press_handle(settings, &[chord("enter")], cx)?;
    let mut typed_saved = String::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.stored(&homepage).as_deref() == Some("https://typed.test") && c.settings.drafts.is_empty() && c.settings.saving.is_empty())? {
            typed_saved = config_get("browser.homepage", None)?;
            break;
        }
    }
    ensure!(typed_saved == "https://typed.test", "Return did not save the field: wheel config get reads {typed_saved:?}, model {:?}", window.update(cx, |c, _, _| (c.settings.stored(&homepage), c.settings.refusals.clone(), c.settings.drafts.clone()))?);
    // Another client writes: the window shows the new value without being asked.
    let other = config(&["set", "browser.homepage", "https://other.test", "--machine"])?;
    ensure!(other.status.success(), "config set from the CLI failed: {}", String::from_utf8_lossy(&other.stderr));
    let mut seen_other = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        seen_other = window.update(cx, |c, _, _| c.settings.stored(&homepage))?;
        if seen_other.as_deref() == Some("https://other.test") {
            break;
        }
    }
    ensure!(seen_other.as_deref() == Some("https://other.test"), "the CLI's write never reached the window: {seen_other:?}");
    // A refused value shows under the field and stays in it.
    let int_field = window.update(cx, |c, _, _| c.settings.settings.iter().find(|s| s.step.is_none() && matches!(s.kind, wheel_proto::SettingKind::Int | wheel_proto::SettingKind::Float)).map(|s| c.settings.field(Layer::Global, &s.key)))?
        .ok_or_else(|| anyhow::anyhow!("the daemon lists no number key to refuse a word for"))?;
    window.update(cx, |c, _, _| {
        let tab = Tab::ALL.into_iter().find(|tab| tab.topic() == Some(Topic::of(&int_field.key))).unwrap();
        c.settings_tab(tab);
        c.edit_setting(int_field.clone());
    })?;
    type_text("big", cx)?;
    press_handle(settings, &[chord("enter")], cx)?;
    let mut refusal = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        refusal = window.update(cx, |c, _, _| c.settings.refusals.get(&int_field).cloned())?;
        if refusal.is_some() {
            break;
        }
    }
    if refusal.is_none() {
        let (text, stored, editing, fields) = window.update(cx, |c, _, _| (c.settings.text(&int_field), c.settings.stored(&int_field), c.settings_edit.is_some(), c.fields_json()))?;
        anyhow::bail!("wheeld accepted `big` for {}, or the refusal never showed: field text {text:?}, stored {stored:?}, still editing {editing}, open fields {fields}", int_field.key);
    }
    window.update(cx, |c, _, _| c.settings.revert(&int_field))?;
    // The clear button: the key leaves the file and the default is back.
    window.update(cx, |c, _, _| c.clear_setting(&homepage))?;
    let mut cleared = String::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.stored(&homepage).is_none() && c.settings.saving.is_empty())? {
            cleared = config_get("browser.homepage", None)?;
            break;
        }
    }
    ensure!(cleared == homepage_before, "clearing left wheel config get at {cleared:?}, was {homepage_before:?}");
    // The Chat page: a switch written by its control, the search, the count and the toml.
    window.update(cx, |c, _, _| c.settings_tab(Tab::Chat))?;
    let chat_bool = window.update(cx, |c, _, _| c.settings.settings_in(Layer::Global, Topic::Chat).into_iter().find(|s| s.kind == wheel_proto::SettingKind::Bool).map(|s| (s.key.clone(), s.value.clone())))?;
    let (bool_key, bool_before) = chat_bool.ok_or_else(|| anyhow::anyhow!("the Chat topic lists no switch"))?;
    let flipped = if bool_before == "true" { "false" } else { "true" };
    let bool_field = window.update(cx, |c, _, _| c.settings.field(Layer::Global, &bool_key))?;
    window.update(cx, |c, _, _| c.write_control(&bool_field, flipped.to_owned()))?;
    let mut bool_after = String::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.stored(&bool_field).as_deref() == Some(flipped))? {
            bool_after = config_get(&bool_key, None)?;
            break;
        }
    }
    ensure!(bool_after == flipped, "the switch for {bool_key} did not write {flipped}: config get {bool_after:?}");
    let (chat_changed, chat_toml) = window.update(cx, |c, _, _| {
        c.settings.page_mut(Topic::Chat).show_toml = true;
        (c.settings.topic_changed(Topic::Chat).len(), c.settings.topic_toml(Topic::Chat))
    })?;
    ensure!(chat_changed >= 1 && chat_toml.contains(&format!("= {flipped}")), "the Chat footer counts {chat_changed} changed and the toml reads {chat_toml:?}");
    window.update(cx, |c, _, _| c.settings_edit = Some(wheel_gpui::view::SettingsEdit::Search(Topic::Chat)))?;
    type_text("font", cx)?;
    draw_settings(window, Some(output.join("client-settings-chat.png")), cx)?;
    let (chat_query, chat_rows, chat_all) = window.update(cx, |c, _, _| (c.settings.page(Topic::Chat).query.clone(), c.settings.topic_rows(Topic::Chat).iter().map(|s| s.key.clone()).collect::<Vec<_>>(), c.settings.settings_in(Layer::Global, Topic::Chat).len()))?;
    ensure!(chat_query == "font" && !chat_rows.is_empty() && chat_rows.len() < chat_all, "searching `font` on Chat left query {chat_query:?} and rows {chat_rows:?} of {chat_all}");
    // Reset all over two set keys: two unsets in flight, both answered, both gone from the file.
    let (second_field, second_value) = window.update(cx, |c, _, _| c.settings.settings_in(Layer::Global, Topic::Chat).into_iter().filter(|s| s.key != bool_key).find_map(|s| match s.kind {
        wheel_proto::SettingKind::Bool => Some((c.settings.field(Layer::Global, &s.key), if s.value == "true" { "false".to_owned() } else { "true".to_owned() })),
        wheel_proto::SettingKind::Choice => s.choices.iter().find(|ch| **ch != s.value).map(|ch| (c.settings.field(Layer::Global, &s.key), ch.clone())),
        _ => None,
    }))?.ok_or_else(|| anyhow::anyhow!("the Chat topic lists no second switch or choice"))?;
    window.update(cx, |c, _, _| {
        c.settings_edit = None;
        c.settings.page_mut(Topic::Chat).query.clear();
        c.write_control(&second_field, second_value.clone());
    })?;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.stored(&second_field).is_some() && c.settings.saving.is_empty())? {
            break;
        }
    }
    ensure!(window.update(cx, |c, _, _| c.settings.stored(&second_field).as_deref() == Some(second_value.as_str()))?, "writing {second_value} to {} did not land: refusals {:?}", second_field.key, window.update(cx, |c, _, _| c.settings.refusals.clone())?);
    let reset_keys: Vec<String> = window.update(cx, |c, _, _| c.settings.topic_changed(Topic::Chat).iter().map(|s| s.key.clone()).collect())?;
    ensure!(reset_keys.len() >= 2, "Reset all needs two set keys, has {reset_keys:?}");
    window.update(cx, |c, _, _| {
        for key in &reset_keys {
            let field = c.settings.field(Layer::Global, key);
            c.clear_setting(&field);
        }
    })?;
    let mut reset_left = reset_keys.len();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        reset_left = window.update(cx, |c, _, _| c.settings.topic_changed(Topic::Chat).len())?;
        if reset_left == 0 && window.update(cx, |c, _, _| c.settings.saving.is_empty())? {
            break;
        }
    }
    ensure!(reset_left == 0 && config_get(&bool_key, None)? == bool_before, "Reset all left {reset_left} keys set; {bool_key} reads {:?}", config_get(&bool_key, None)?);
    // The Project tab: the fixture's space, its own wheel.toml, a value written there.
    window.update(cx, |c, _, _| c.settings_tab(Tab::Project))?;
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let project_space = std::env::var("WHEEL_CLIENT_SPACE")?;
    let (project_file, project_topics) = window.update(cx, |c, _, _| (c.settings.file(Layer::Project), Topic::ALL.iter().filter(|t| !c.settings.settings_in(Layer::Project, **t).is_empty()).map(|t| t.title()).collect::<Vec<_>>()))?;
    ensure!(project_file.as_deref().is_some_and(|f| f.ends_with("wheel.toml")) && project_topics.contains(&"General"), "the Project tab shows file {project_file:?} and topics {project_topics:?}");
    let project_field = window.update(cx, |c, _, _| c.settings.field(Layer::Project, "browser.homepage"))?;
    ensure!(project_field.project.as_deref() == Some(project_space.as_str()), "the project field names {:?}", project_field.project);
    window.update(cx, |c, _, _| c.edit_setting(project_field.clone()))?;
    type_text("https://project.test", cx)?;
    press_handle(settings, &[chord("enter")], cx)?;
    let mut project_value = String::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.stored(&project_field).as_deref() == Some("https://project.test"))? {
            project_value = config_get("browser.homepage", Some(&project_space))?;
            break;
        }
    }
    ensure!(project_value == "https://project.test", "the project's value did not land: config get --space reads {project_value:?}");
    let machine_value_under_project = config_get("browser.homepage", None)?;
    ensure!(machine_value_under_project == homepage_before, "writing the project's file changed the machine's value to {machine_value_under_project:?}");
    draw_settings(window, Some(output.join("client-settings-project.png")), cx)?;
    window.update(cx, |c, _, _| c.clear_setting(&project_field))?;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.stored(&project_field).is_none() && c.settings.saving.is_empty())? {
            break;
        }
    }
    ensure!(config_get("browser.homepage", Some(&project_space))? == homepage_before, "clearing the project's value did not bring the layer below back");
    // Artifacts: the built-ins wheeld carries.
    window.update(cx, |c, _, _| c.settings_tab(Tab::Artifacts))?;
    let mut builtins = Vec::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.builtins.loaded)? {
            builtins = window.update(cx, |c, _, _| c.settings.builtins.builtins.iter().map(|b| json!({"name": b.name, "shipped": b.shipped_version, "installed": b.installed_version, "action": format!("{:?}", wheel_gpui::settings::builtin_action(b))})).collect())?;
            break;
        }
    }
    ensure!(!builtins.is_empty(), "the Artifacts tab listed no built-ins: {:?}", window.update(cx, |c, _, _| c.settings.builtins.clone())?);
    draw_settings(window, Some(output.join("client-settings-artifacts.png")), cx)?;
    // Guidance: the brief and the files, and Open in Editor answered with the path (not launched here).
    window.update(cx, |c, _, _| c.settings_tab(Tab::Guidance))?;
    let mut guidance_segments = Vec::new();
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        if window.update(cx, |c, _, _| c.settings.guidance.loaded())? {
            guidance_segments = window.update(cx, |c, _, _| c.settings.guidance.segments().iter().map(|s| json!({"id": s.id, "bytes": s.text.len()})).collect())?;
            break;
        }
    }
    ensure!(guidance_segments.len() >= 2, "the Guidance tab never loaded: {:?}", window.update(cx, |c, _, _| c.settings.guidance.error.clone())?);
    window.update(cx, |c, _, _| c.open_guidance_file(None))?;
    let mut guidance_opened = None;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        guidance_opened = window.update(cx, |c, _, _| c.settings.opened_file.clone())?;
        if guidance_opened.is_some() {
            break;
        }
    }
    ensure!(guidance_opened.as_ref().is_some_and(|(_, how)| how == "not launched"), "Open in Editor on a hidden window: {guidance_opened:?}");
    draw_settings(window, Some(output.join("client-settings-guidance.png")), cx)?;
    // Keys: the keybind field and the actions table; Devices: what wheeld says about remote access.
    window.update(cx, |c, _, _| c.settings_tab(Tab::Keys))?;
    draw(window, None, cx)?;
    let keys_rows = window.update(cx, |c, _, _| c.settings.settings_in(Layer::Global, Topic::Keys).iter().map(|s| s.key.clone()).collect::<Vec<_>>())?;
    ensure!(keys_rows == ["keybind"], "the Keys page lists {keys_rows:?}");
    window.update(cx, |c, _, _| c.settings_tab(Tab::Devices))?;
    let mut devices_known = false;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        devices_known = window.update(cx, |c, _, _| c.settings.devices.info.is_some())?;
        if devices_known {
            break;
        }
    }
    ensure!(devices_known, "the Devices tab never heard remote_info");
    let qr_rows = wheel_gpui::appkit::images::qr_rows("{\"url\":\"wss://127.0.0.1:7430/ws\"}").len();
    ensure!(qr_rows >= 21, "CoreImage drew {qr_rows} QR rows");
    let devices_state = window.update(cx, |c, _, _| json!({"listen": c.settings.devices.info.as_ref().and_then(|i| i.listen.clone()), "unavailable": c.settings.devices.unavailable(), "paired": c.settings.devices.paired.len(), "qr_rows": qr_rows}))?;
    draw_settings(window, Some(output.join("client-settings-devices.png")), cx)?;
    // Esc closes the window and the keyboard goes back.
    press_handle(settings, &[chord("escape")], cx)?;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        if !window.update(cx, |c, _, _| c.settings_open)? {
            break;
        }
    }
    ensure!(!window.update(cx, |c, _, _| c.settings_open)?, "Esc left the Settings window open");
    let settings_report = json!({"rows_per_topic": rows_per_topic, "machine_file": global_file, "project_file": project_file, "folder_access": folder_title, "log_shipping": logs_title, "command_line": command_line_state,
        "typed_saved": typed_saved, "cli_write_seen": seen_other, "refusal": refusal, "cleared_to": cleared, "chat": {"switch": bool_key, "written": bool_after, "changed": chat_changed, "toml": chat_toml, "query": chat_query, "rows": chat_rows, "all": chat_all, "reset_keys": reset_keys},
        "project": {"space": project_space, "value": project_value, "machine_unchanged": machine_value_under_project, "topics": project_topics}, "builtins": builtins, "guidance": {"segments": guidance_segments, "opened": guidance_opened},
        "devices": devices_state});
    Ok((Run { connection, layouts, window, native, markers, output }, settings_report))
}

/// Notices, the pairing window and the quarantine card.
async fn notices(run: Run, native_panes: Vec<(String, String)>, cx: &mut AsyncApp) -> Result<(Run, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // Notices (Toasts.swift), the pairing window (PairingWindow.swift) and the quarantine card
    // (QuarantineCard.swift). `wheel notify` posts a toast to every client; it names a pane, so
    // the notice has the buttons `--button` names and no others; `--clear` takes it down.
    let wheel = |args: &[&str]| -> Result<std::process::Output> {
        let cli = std::env::var("WHEEL_CLIENT_CLI")?;
        Ok(std::process::Command::new(&cli).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?)
    };
    let toast_pane = native_panes[0].0.clone();
    let posted = wheel(&["notify", "The fixture says hello", "--id", "check", "--level", "warning", "--pane", &toast_pane, "--button", "focus", "--button", "close", "--button", "Say=true"])?;
    ensure!(posted.status.success(), "wheel notify failed: {}", String::from_utf8_lossy(&posted.stderr));
    let mut toast_ids: Vec<String> = vec![];
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        toast_ids = window.update(cx, |c, _, _| c.toasts().iter().map(|t| t.id.clone()).collect())?;
        if toast_ids.iter().any(|id| id == "notify:check") {
            break;
        }
    }
    ensure!(toast_ids.iter().any(|id| id == "notify:check"), "the notify toast never showed: {toast_ids:?}");
    let toast = window.update(cx, |c, _, _| c.toasts().into_iter().find(|t| t.id == "notify:check"))?.unwrap();
    ensure!(toast.text == "The fixture says hello" && toast.level == wheel_gpui::toasts::Level::Warning, "toast read {toast:?}");
    // A command button: success takes its notice down, a failure says the command's last line.
    for (id, button) in [("press-ok", "Say=true"), ("press-bad", "Say=echo no >&2; exit 1")] {
        let posted = wheel(&["notify", "Press me", "--id", id, "--button", button])?;
        ensure!(posted.status.success(), "wheel notify failed: {}", String::from_utf8_lossy(&posted.stderr));
        let key = format!("notify:{id}");
        let mut act = None;
        for _ in 0..50 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            act = window.update(cx, |c, _, _| c.toasts().into_iter().find(|t| t.id == key).and_then(|t| t.actions.into_iter().next()).map(|a| a.act))?;
            if act.is_some() {
                break;
            }
        }
        let act = act.with_context(|| format!("{key} never offered its button"))?;
        window.update(cx, |c, _, cx| c.run_toast_action(&act, cx))?;
        let failure = format!("run:{key}:Say");
        let mut ended = false;
        for _ in 0..50 {
            pump(&mut connection, 100, &mut layouts, window, cx).await?;
            ended = window.update(cx, |c, _, _| {
                let toasts = c.toasts();
                if id == "press-ok" { !toasts.iter().any(|t| t.id == key) } else { toasts.iter().any(|t| t.id == failure && t.text == "Say failed: no") }
            })?;
            if ended {
                break;
            }
        }
        ensure!(ended, "pressing {button} on {key} never ended as expected");
    }
    window.update(cx, |c, _, _| {
        c.remove_toast("notify:press-bad");
        c.remove_toast("run:notify:press-bad:Say");
    })?;
    let toast_actions: Vec<&str> = toast.actions.iter().map(|a| a.title.as_ref()).collect();
    ensure!(toast_actions == ["Focus pane", "Close pane", "Say"], "a toast about pane {toast_pane} offers {toast_actions:?}");
    // A second notice with the same id replaces the first; a long one draws as a card.
    let long = "A second notice with the same id replaces the first one, and one this long is a card rather than a pill.";
    wheel(&["notify", long, "--id", "check"])?;
    let mut replaced = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        replaced = window.update(cx, |c, _, _| c.toasts().iter().filter(|t| t.id == "notify:check").count() == 1 && c.toasts().iter().any(|t| t.text == long && !t.compact()))?;
        if replaced {
            break;
        }
    }
    ensure!(replaced, "the second notify did not replace the first");
    // A refused layout op is the layout-error notice, naming the pane the message names.
    window.update(cx, |c, _, _| c.send_layout(|req| ClientMsg::PaneClose { req: Some(req), pane: "p999999".into(), force: true }))?;
    let mut layout_error = None;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        layout_error = window.update(cx, |c, _, _| c.toast_sources.layout_error.clone())?;
        if layout_error.is_some() {
            break;
        }
    }
    ensure!(layout_error.is_some(), "closing a pane that does not exist raised no layout error");
    draw(window, Some(output.join("client-toasts.png")), cx)?;
    let stacked: Vec<String> = window.update(cx, |c, _, _| c.toasts().iter().map(|t| t.id.clone()).collect())?;
    ensure!(stacked == ["layout-error", "notify:check"], "the stack reads {stacked:?}");
    // Dismissing: the layout error's close button forgets it; `--clear` takes the posted one down.
    window.update(cx, |c, _, _| {
        let t = c.toasts().into_iter().find(|t| t.id == "layout-error").unwrap();
        c.dismiss_toast(&t);
    })?;
    wheel(&["notify", "--clear", "check"])?;
    let mut cleared = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        cleared = window.update(cx, |c, _, _| c.toasts().is_empty())?;
        if cleared {
            break;
        }
    }
    ensure!(cleared, "the toasts did not clear");
    // The pairing window: the fixture's wheeld listens for remote clients on an ephemeral loopback
    // port, so a code is issued and the window draws it. A frame saying a paired device connected
    // names it and, with the switch on, closes the window after 1.5 s, cancelling its codes.
    let pairing_reason = window.update(cx, |c, _, _| c.pairing_disabled_reason())?;
    ensure!(pairing_reason.is_none(), "pairing is off: {pairing_reason:?}");
    window.update(cx, |c, _, _| c.show_pairing_window())?;
    let mut pairing_rows = 0;
    for _ in 0..100 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        pairing_rows = window.update(cx, |c, _, _| c.settings.devices.pairing_json(now_ms()).map(|j| c.qr_rows(&j).len()).unwrap_or(0))?;
        if pairing_rows > 0 {
            break;
        }
    }
    ensure!(pairing_rows >= 21, "the pairing window drew {pairing_rows} QR rows");
    let window_tokens = window.update(cx, |c, _, _| c.pairing.window_tokens.len())?;
    ensure!(window_tokens == 1, "the window holds {window_tokens} codes");
    window.update(cx, |c, _, _| c.pairing.details_open = true)?;
    draw(window, Some(output.join("client-pairing.png")), cx)?;
    // Copy code: AppKit writes a concealed item that clears itself after a minute.
    window.update(cx, |c, _, _| c.copy_pairing_code())?;
    let mut copied = false;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        copied = wheel_gpui::view::copied_pairing_code().is_some();
        if copied {
            break;
        }
    }
    ensure!(copied, "Copy code left nothing on the clipboard");
    let copy_answer = window.update(cx, |c, _, _| c.toast_log.iter().rev().find(|l| l.starts_with("pairing code copied")).cloned())?;
    ensure!(copy_answer.as_deref().is_some_and(|l| l.contains("\"copied\":true")), "the concealed item was not written: {copy_answer:?}");
    // The item carries the concealed marker; the clear removes it while the pasteboard holds it,
    // and leaves the pasteboard alone once something else was copied.
    let copied_text = wheel_gpui::appkit::clipboard::text();
    let concealed = wheel_gpui::appkit::clipboard::concealed();
    let cleared = wheel_gpui::appkit::clipboard::clear_concealed();
    let after_clear = wheel_gpui::appkit::clipboard::text();
    wheel_gpui::appkit::clipboard::write_concealed("check code");
    wheel_gpui::appkit::clipboard::set_text("copied since");
    let left = wheel_gpui::appkit::clipboard::clear_concealed();
    let after_left = wheel_gpui::appkit::clipboard::text();
    eprintln!("concealed copy: text {copied_text:?} concealed {concealed} cleared {cleared:?} then {after_clear:?}; left {left:?} then {after_left:?}");
    ensure!(copied_text.as_deref().is_some_and(|t| t.contains("\"token\"")) && concealed, "the pasteboard held {copied_text:?}, concealed {concealed}");
    ensure!(cleared == Some(true) && after_clear.is_none(), "the clear left {after_clear:?} ({cleared:?})");
    ensure!(left == Some(false) && after_left.as_deref() == Some("copied since"), "the clear took what was copied since: {after_left:?} ({left:?})");
    let device = ServerMsg::DeviceConnected { device: "d1".into(), name: "Check phone".into(), address: "127.0.0.1:5".into(), paired: true };
    window.update(cx, |c, _, _| c.on_event(Event::Message(Box::new(device))))?;
    let (connected, close_at) = window.update(cx, |c, _, _| (c.pairing.connected.clone(), c.pairing.close_at))?;
    ensure!(connected.as_deref() == Some("Check phone") && close_at.is_some(), "the window did not take the connection: {connected:?} {close_at:?}");
    let mut pairing_closed = false;
    for _ in 0..60 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        pairing_closed = window.update(cx, |c, _, _| !c.pairing.open)?;
        if pairing_closed {
            break;
        }
    }
    ensure!(pairing_closed, "the pairing window stayed open after a device connected");
    let pairing_events = window.update(cx, |c, _, _| c.pairing.events.clone())?;
    ensure!(pairing_events.len() == 2 && pairing_events[1].contains("“Check phone” connected from 127.0.0.1:5 and paired"), "the events read {pairing_events:?}");
    let cancelled = window.update(cx, |c, _, _| c.toast_log.iter().filter(|l| l.starts_with("pairing window closed: cancelled code")).count())?;
    // The window showed two codes: the one it asked for and the one Copy code made while it was open.
    ensure!(cancelled == 2, "closing cancelled {cancelled} codes, not the window's two");
    // The quarantine card: a pane the last run died drawing is held out of the grid; Open Anyway draws it.
    let held = native_panes[0].0.clone();
    window.update(cx, |c, _, _| c.quarantine.hold(wheel_gpui::crash_guard::Crash::parse(&format!("space:x\npane:{held}\n"), None).unwrap()))?;
    draw(window, Some(output.join("client-quarantine.png")), cx)?;
    // The held pane's native view is gone from the window; Open Anyway brings it back.
    let held_hidden = window.update(cx, |c, _, _| !c.native_panes.contains(&held))?;
    ensure!(held_hidden, "the quarantined pane {held} still has its native view");
    window.update(cx, |c, _, _| c.quarantine.release_pane(&held))?;
    draw(window, None, cx)?;
    let released = window.update(cx, |c, _, _| c.native_panes.contains(&held))?;
    ensure!(released, "Open Anyway did not bring pane {held} back");
    let toast_log = window.update(cx, |c, _, _| c.toast_log.clone())?;
    let notices_report = json!({"toast": {"text": toast.text, "actions": toast_actions, "stack": stacked, "layout_error": layout_error},
        "pairing": {"qr_rows": pairing_rows, "connected": connected, "events": pairing_events, "closed": pairing_closed},
        "quarantine": {"pane": held, "held": held_hidden}, "log": toast_log});
    Ok((Run { connection, layouts, window, native, markers, output }, notices_report))
}

/// The debug server's routes and the Processes card.
async fn debug_server_and_processes(run: Run, terms: Vec<&String>, cx: &mut AsyncApp) -> Result<(Run, wheel_gpui::debug::Server, String, u16, u16, u16, Vec<String>, Value, usize, Value, u64, bool, u16, String)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // Closing the second window above left `native_panes` as the first window's views; the
    // pane opened from the palette is one more of them.
    // wheeld stops, stays away for 1.5 s and starts again on the same port; tools/check.py does
    // the restart when it sees the request file.
    // The debug server (wheel-ynjo.18): the same loopback endpoint the Swift app has, guarded the
    // same way, reading the client and driving its process card.
    let mut debug = wheel_gpui::debug::start(0, &default_token_file())?;
    let token = std::fs::read_to_string(default_token_file())?.trim().to_owned();
    let bearer = format!("Bearer {token}");
    let auth: [(&str, &str); 1] = [("Authorization", &bearer)];
    macro_rules! call {
        ($method:literal, $target:expr) => {
            http(&mut debug, $method, &$target, &auth, &mut connection, &mut layouts, window, cx).await?
        };
    }
    macro_rules! state {
        () => { call!("GET", "/state").1 };
    }
    let (unauthorized, _) = http(&mut debug, "GET", "/state", &[], &mut connection, &mut layouts, window, cx).await?;
    ensure!(unauthorized == 401, "a request without the token got {unauthorized}");
    let (origin_refused, _) = http(&mut debug, "GET", "/state", &[auth[0], ("Origin", "http://example.test")], &mut connection, &mut layouts, window, cx).await?;
    ensure!(origin_refused == 403, "a browser origin got {origin_refused}");
    let (missing, _) = call!("GET", "/nothing");
    ensure!(missing == 404, "an unknown route got {missing}");
    let (code, state) = call!("GET", "/state");
    ensure!(code == 200, "GET /state got {code}: {state}");
    let fixture_space = std::env::var("WHEEL_CLIENT_SPACE")?;
    ensure!(state["active"] == fixture_space, "state shows {} active, not the fixture space {fixture_space}", state["active"]);
    ensure!(state["connection"] == "connected" && state["hidden"] == true, "state: {}", state);
    let state_keys: Vec<String> = state.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    ensure!(state["panes"][terms[1].as_str()]["kind"] == "terminal", "state lacks the second terminal pane: {}", state["panes"]);
    // The fixture's terminals sit in a `read` loop that echoes lines: Ctrl-D ends it, and the
    // shell under it runs the sleep, which the list then shows under that pane.
    let sleep_term = state["panes"][terms[1].as_str()]["term"].as_str().unwrap_or_default().to_owned();
    let (sent, _, err) = run_pumped(&["term", "send", &sleep_term, "\u{4}"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(sent, "wheel term send failed: {err}");
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let (sent, _, err) = run_pumped(&["term", "send", &sleep_term, "sleep 4243", "--enter"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(sent, "wheel term send failed: {err}");
    // The processes entry point opens the card, and the card lists on its own: nothing
    // below asks `/procs?action=list` until the timer is proven.
    window.update(cx, |c, _, _| c.toggle_processes())?;
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let opened = state!();
    ensure!(opened["processes_card"]["space"] == fixture_space, "the card did not open for the space: {}", opened["processes_card"]);
    let mut sleep_row = Value::Null;
    let mut lists_seen = 0usize;
    for _ in 0..30 {
        pump(&mut connection, 250, &mut layouts, window, cx).await?;
        // The timer fires a redraw; the hidden window still needs a draw to render, so each pass draws.
        draw(window, None, cx)?;
        let s = state!();
        lists_seen = s["log"].as_array().map(|l| l.iter().filter(|e| e.as_str().is_some_and(|e| e.contains(" processes: "))).count()).unwrap_or(0);
        if let Some(row) = s["procs"][fixture_space.as_str()].as_array().and_then(|a| a.iter().find(|p| p["command"] == "sleep 4243" && p["pane"] == terms[1].as_str())) {
            sleep_row = row.clone();
            break;
        }
    }
    ensure!(!sleep_row.is_null(), "the sleep never listed under pane {} ({lists_seen} lists seen): {}", terms[1], state!()["procs"]);
    // The card asks again every 2 s while open: a second list line within 5 s.
    for _ in 0..20 {
        if lists_seen >= 2 {
            break;
        }
        pump(&mut connection, 250, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        lists_seen = state!()["log"].as_array().map(|l| l.iter().filter(|e| e.as_str().is_some_and(|e| e.contains(" processes: "))).count()).unwrap_or(0);
    }
    ensure!(lists_seen >= 2, "the open card listed only {lists_seen} time(s) in 5 s: its 2 s refresh never ran");
    let sleep_pid = sleep_row["pid"].as_u64().unwrap_or_default();
    // Typing filters the rows; a click on the row (through its route) opens its details.
    call!("POST", "/type?text=sleep%204");
    let (code, _) = call!("POST", format!("/procs?action=choose&pid={sleep_pid}"));
    ensure!(code == 200, "choose got {code}");
    let card = state!();
    ensure!(card["processes_card"]["filter"] == "sleep 4", "typing did not reach the filter: {}", card["processes_card"]);
    let card_rows = card["processes_card"]["rows"].clone();
    ensure!(card_rows.as_array().is_some_and(|r| r.iter().all(|p| p["name"] == "sleep 4243") && !r.is_empty()), "the filtered card rows are not the sleep: {card_rows}");
    ensure!(card["processes_card"]["chosen"] == sleep_pid, "the chosen row is not the sleep: {}", card["processes_card"]);
    let shot_path = output.join("client-processes.png");
    let (code, snap) = call!("POST", format!("/window/snapshot?path={}", shot_path.display()));
    ensure!(code == 200, "snapshot got {code}: {snap}");
    let snapshot_bytes = std::fs::metadata(&shot_path).map(|m| m.len()).unwrap_or(0);
    ensure!(snapshot_bytes > 5000, "the window snapshot is missing or blank: {snapshot_bytes} bytes");
    // Stop takes the row out of the list the card asks for again on its own.
    let (code, _) = call!("POST", format!("/procs?space={fixture_space}&action=stop&pid={sleep_pid}"));
    ensure!(code == 200, "stop got {code}");
    let mut stopped = false;
    for _ in 0..30 {
        pump(&mut connection, 250, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        let s = state!();
        if !s["procs"][fixture_space.as_str()].as_array().is_some_and(|a| a.iter().any(|p| p["pid"] == sleep_pid)) {
            stopped = true;
            break;
        }
    }
    ensure!(stopped, "pid {sleep_pid} never left the list after Stop");
    let (code, escaped) = call!("POST", "/key?keys=escape");
    ensure!(code == 200 && escaped["taken"] == true, "escape got {code}: {escaped}");
    let closed = state!();
    ensure!(closed["processes_card"].is_null(), "the card stayed open after Esc: {}", closed["processes_card"]);
    // The same frame without the card differs from the one with it: the card was drawn.
    let closed_shot = output.join("client-processes-closed.png");
    let (code, _) = call!("POST", format!("/window/snapshot?path={}", closed_shot.display()));
    ensure!(code == 200, "second snapshot got {code}");
    let closed_bytes = std::fs::read(&closed_shot)?;
    ensure!(closed_bytes != std::fs::read(&shot_path)?, "the snapshot with the card open is identical to the one without it");
    std::fs::remove_file(&closed_shot)?;
    // A hidden window refuses the routes that would show it or feed it input.
    let (front_refused, _) = call!("POST", "/window/front");
    ensure!(front_refused == 403, "a hidden window answered the front route with {front_refused}");
    Ok((Run { connection, layouts, window, native, markers, output }, debug, bearer, unauthorized, origin_refused, missing, state_keys, sleep_row, lists_seen, card_rows, snapshot_bytes, stopped, front_refused, fixture_space))
}

/// The pane grid: a space of its own, splits, a real header drag, dock, and a popped card.
async fn pane_grid(run: Run, first_session_id: String, mut debug: wheel_gpui::debug::Server, bearer: String, cx: &mut AsyncApp) -> Result<(Run, wheel_gpui::debug::Server, String, String, String, String, [f64; 4], [f64; 4], Vec<String>, Value, [f64; 4], Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let auth: [(&str, &str); 1] = [("Authorization", &bearer)];
    macro_rules! call {
        ($method:literal, $target:expr) => {
            http(&mut debug, $method, &$target, &auth, &mut connection, &mut layouts, window, cx).await?
        };
    }
    macro_rules! state {
        () => { call!("GET", "/state").1 };
    }
    // The pane grid (wheel-ynjo.8.1): a space of its own, shown by a focus request; the header's
    // menu splits it; a real header drag onto another pane's middle swaps the two, a drag held
    // on an edge docks beside it; the header's buttons pop and background a pane; a focus request
    // moves the pane focus; the menu moves a pane into a new space.
    macro_rules! until {
        ($what:expr, $cond:expr) => {{
            let mut got = Value::Null;
            let mut held = false;
            for _ in 0..60 {
                pump(&mut connection, 100, &mut layouts, window, cx).await?;
                draw(window, None, cx)?;
                got = state!();
                // A frame read while the grid animates is a step of the motion, not where it ends.
                if got["grid_motion"]["moving"] != true && ($cond)(&got) {
                    held = true;
                    break;
                }
            }
            ensure!(held, "{} never happened: {}", $what, got);
            got
        }};
    }
    let grid_dir = std::env::temp_dir().join(format!("wheel-gpui-grid-{}", std::process::id()));
    std::fs::create_dir_all(&grid_dir)?;
    let (ok, out, err) = run_pumped(&["space", "new", "--dir", &grid_dir.to_string_lossy(), "--name", "grid", "--session", &first_session_id], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space new grid failed: {err}");
    let grid = out.trim().to_owned();
    let (ok, _, err) = run_pumped(&["space", "focus", &grid], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space focus failed: {err}");
    let shown = until!("the grid space showing after wheel space focus", |s: &Value| s["active"] == grid.as_str());
    let grid_panes = |s: &Value| -> Vec<String> {
        s["spaces"].as_array().and_then(|a| a.iter().find(|x| x["id"] == grid.as_str())).and_then(|x| x["panes"].as_array())
            .map(|p| p.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
    };
    let grid_a = grid_panes(&shown).first().cloned().ok_or_else(|| anyhow::anyhow!("the grid space has no pane"))?;
    let menu_ids: Vec<String> = shown["panes"][grid_a.as_str()]["menu"].as_array().map(|m| m.iter().filter_map(|i| i["id"].as_str().map(str::to_owned)).collect()).unwrap_or_default();
    ensure!(menu_ids.contains(&"move".to_owned()) && !menu_ids.iter().any(|i| i.starts_with("move-space:")), "the pane menu lists spaces instead of Move to Space…: {menu_ids:?}");
    ensure!(shown["panes"][grid_a.as_str()]["header_buttons"]["split-right"]["frame"].is_array(), "the header reports no buttons: {}", shown["panes"][grid_a.as_str()]);
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_a}&item=split-right"));
    ensure!(code == 200, "split-right got {code}");
    // The split's new pane takes the focus once wheeld makes it (AppModel.split's `showing: .pane`).
    let two = until!("a second pane, focused, after Split Right", |s: &Value| grid_panes(s).len() == 2 && grid_panes(s).iter().any(|p| p != &grid_a && s["panes"][p.as_str()]["focused"] == true));
    let grid_b = grid_panes(&two).into_iter().find(|p| p != &grid_a).unwrap_or_default();
    // Split Down by a real press on the header's button: it splits and starts no drag.
    let button = two["panes"][grid_b.as_str()]["header_buttons"]["split-down"]["frame"].clone();
    let at = [button[0].as_f64().unwrap_or(0.) + 9., button[1].as_f64().unwrap_or(0.) + 9.];
    native.call(json!({"op":"post_mouse","kind":"down","point":at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":at}));
    let three = until!("a third pane after a press on Split Down", |s: &Value| grid_panes(s).len() == 3);
    ensure!(three["sidebar"]["pane_drag"].is_null(), "a press on a header button started a drag: {}", three["sidebar"]["pane_drag"]);
    let grid_c = grid_panes(&three).into_iter().find(|p| p != &grid_a && p != &grid_b).unwrap_or_default();
    let frame = |s: &Value, pane: &str| -> [f64; 4] {
        let f = &s["panes"][pane]["frame"];
        [0, 1, 2, 3].map(|i| f[i].as_f64().unwrap_or(-1.))
    };
    // The real drag: press the first pane's header, move onto the third's middle, release.
    let (a, c) = (frame(&three, &grid_a), frame(&three, &grid_c));
    let grip = [a[0] + 30., a[1] + 11.];
    let middle = [c[0] + c[2] / 2., c[1] + c[3] / 2.];
    let pressed = native.call(json!({"op":"post_mouse","kind":"down","point":grip}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    let dragged = native.call(json!({"op":"post_mouse","kind":"drag","point":[grip[0] + 20., grip[1] + 20.]}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":middle}));
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let over = state!();
    let log_tail: Vec<Value> = over["log"].as_array().map(|l| l.iter().rev().take(8).cloned().collect()).unwrap_or_default();
    ensure!(over["sidebar"]["pane_drag"]["drop"] == json!({"target": grid_c, "zone": "center"}), "the drag over the third pane's middle reads {} (press at {grip:?} hit {pressed}, drag hit {dragged}; frames {a:?} {c:?}; log {log_tail:?}; presses {:?})", over["sidebar"]["pane_drag"], window.update(cx, |c, _, _| c.presses.iter().rev().take(4).cloned().collect::<Vec<_>>())?);
    ensure!(over["grid_drop_highlight"] == json!(c), "the swap lights {}, not the whole target {c:?}", over["grid_drop_highlight"]);
    draw(window, Some(output.join("client-pane-swap.png")), cx)?;
    native.call(json!({"op":"post_mouse","kind":"up","point":middle}));
    let swapped = until!("the swap", |s: &Value| frame(s, &grid_a) == c && frame(s, &grid_c) == a);
    ensure!(swapped["sidebar"]["pane_drag"].is_null() && swapped["grid_drop_highlight"].is_null(), "the drag outlived its drop: {}", swapped["sidebar"]["pane_drag"]);
    // Dock: the second pane held on the left quarter of the first (now bottom right).
    let (code, _) = call!("POST", format!("/panedrag?action=start&pane={grid_b}"));
    ensure!(code == 200, "panedrag start got {code}");
    let (code, _) = call!("POST", format!("/panedrag?action=hover&target=pane:{grid_a}:left"));
    ensure!(code == 200, "panedrag hover got {code}");
    let docking = state!();
    let f = frame(&docking, &grid_a);
    ensure!(docking["grid_drop_highlight"] == json!([f[0], f[1], f[2] * 0.5, f[3]]), "the dock lights {}, not the left half of {f:?}", docking["grid_drop_highlight"]);
    ensure!(docking["sidebar"]["pane_drag"]["hint"] == format!("Dock {grid_b} on the left of {grid_a}"), "the dock hint reads {}", docking["sidebar"]["pane_drag"]["hint"]);
    draw(window, Some(output.join("client-pane-dock.png")), cx)?;
    let (code, _) = call!("POST", "/panedrag?action=drop");
    ensure!(code == 200, "panedrag drop got {code}");
    let docked = until!("the dock", |s: &Value| { let (b, a) = (frame(s, &grid_b), frame(s, &grid_a)); b[0] >= 0. && b[0] < a[0] && b[1] == a[1] && b[3] == a[3] });
    // A focus request for a pane moves this window's focus to it (the header press above focused the first).
    ensure!(docked["panes"][grid_c.as_str()]["focused"] == false, "the third pane was focused before the request: {}", docked["focus_key"]);
    let (ok, _, err) = run_pumped(&["pane", "focus", &grid_c], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane focus failed: {err}");
    until!("the third pane focused by wheel pane focus", |s: &Value| s["panes"][grid_c.as_str()]["focused"] == true);
    // The header's buttons: Pop out, then back with the CLI; Background, then back.
    let site_list = |s: &Value, key: &str| s["spaces"].as_array().and_then(|a| a.iter().find(|x| x["id"] == grid.as_str())).map(|x| x[key].clone()).unwrap_or_default();
    // The popped pane draws as a card over the grid (wheel-ynjo.7.3). The third pane becomes a
    // terminal, which GPUI draws inside the card; the first becomes a browser, a native view the
    // card (and the tray below) must be cut out of. The first is a terminal again after the tray.
    let (ok, _, err) = run_pumped(&["pane", "kind", &grid_c, "terminal"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane kind {grid_c} terminal failed: {err}");
    until!("a terminal drawn in the third pane", |s: &Value| s["panes"][grid_c.as_str()]["terminal"]["attached"] == true && s["panes"][grid_c.as_str()]["native"] == false);
    let (ok, _, err) = run_pumped(&["pane", "kind", &grid_a, "browser", "--page", "about:blank"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane kind {grid_a} browser failed: {err}");
    until!("a browser view in the first pane", |s: &Value| s["panes"][grid_a.as_str()]["native"] == true);
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_c}&item=pop"));
    ensure!(code == 200, "pop got {code}");
    let popped = until!("the third pane popped", |s: &Value| site_list(s, "popped") == json!([grid_c]));
    ensure!(!grid_panes(&popped).contains(&grid_c), "a popped pane stayed in the grid: {:?}", grid_panes(&popped));
    let four = |v: &Value| -> [f64; 4] { [0, 1, 2, 3].map(|i| v[i].as_f64().unwrap_or(-1.)) };
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.5);
    let body_of = |f: [f64; 4]| [f[0], f[1] + f64::from(TITLE), f[2], f[3] - f64::from(TITLE)];
    let card_now = |s: &Value| four(&s["cards"][0]["frame"]);
    let term_body = |s: &Value| four(&s["panes"][grid_c.as_str()]["terminal"]["body"]);
    // GPUI lays the terminal out inside the card's 1 pt border: each edge within 2 pt of the body.
    let in_body = |a: [f64; 4], b: [f64; 4]| [a[0] - b[0], a[1] - b[1], (a[0] + a[2]) - (b[0] + b[2]), (a[1] + a[3]) - (b[1] + b[3])].iter().all(|d| d.abs() <= 2.0);
    let carded = until!("the popped pane in a card with its terminal drawn on the card's body", |s: &Value| s["cards"].as_array().is_some_and(|c| c.len() == 1)
        && in_body(term_body(s), body_of(card_now(s))));
    ensure!(carded["cards"][0]["panes"] == json!([grid_c]), "the card holds {}, not the popped pane", carded["cards"][0]["panes"]);
    let card_before = card_now(&carded);
    ensure!(near(frame(&carded, &grid_c), card_before), "the popped pane fills {:?}, not its card {card_before:?}", frame(&carded, &grid_c));
    let area = four(&json!(window.update(cx, |c, _, _| { let r = c.grid_area(); [r.x, r.y, r.w, r.h] })?));
    ensure!(card_before[0] >= area[0] && card_before[1] >= area[1] && card_before[0] + card_before[2] <= area[0] + area[2] + 0.5 && card_before[1] + card_before[3] <= area[1] + area[3] + 0.5,
        "the card {card_before:?} is not inside the grid {area:?}");
    // The grid's browser has the card cut out of it, so GPUI's card is the one on top there; the
    // card's terminal is GPUI's drawing, with no native view of its own.
    let holes = covers(&carded["panes"][grid_a.as_str()]);
    ensure!(holes.len() == 1 && near(four(&holes[0]), card_before), "the grid browser under the card has holes {holes:?}, not the card {card_before:?}");
    let card_native = carded["panes"][grid_c.as_str()]["native"].clone();
    ensure!(card_native == false && carded["panes"][grid_c.as_str()]["bridge"].is_null(), "the card's terminal has a native view: {}", carded["panes"][grid_c.as_str()]["bridge"]);
    // Where the card covers the grid browser, the pointer lands on no native view (GPUI's card
    // takes it), and the grid browser's mask keeps the rects around the hole.
    let inside = [card_before[0] + 30., card_before[1] + f64::from(TITLE) + 30.];
    let hit = native.call(json!({"op":"hit","point":inside}));
    ensure!(hit["pane"].is_null(), "a point inside the card's body at {inside:?} hits native view {hit}, not the card GPUI draws");
    let rects = carded["panes"][grid_a.as_str()]["bridge"]["mask_rects"].as_u64().unwrap_or(0);
    ensure!(rects > 1, "the grid browser's mask keeps {rects} rect(s): the card was not cut out of it");
    draw(window, Some(output.join("client-popped-card.png")), cx)?;
    // A real drag on the card's header moves it, and its terminal goes with it.
    let header_at = [card_before[0] + 40., card_before[1] + 11.];
    let moved_by = [-80., 50.];
    native.call(json!({"op":"post_mouse","kind":"down","point":header_at}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    for step in 1..=4 {
        let k = f64::from(step) / 4.;
        native.call(json!({"op":"post_mouse","kind":"drag","point":[header_at[0] + moved_by[0] * k, header_at[1] + moved_by[1] * k]}));
        pump(&mut connection, 60, &mut layouts, window, cx).await?;
    }
    let dragging = state!();
    ensure!(dragging["card_drag"]["pane"] == grid_c.as_str() && dragging["sidebar"]["pane_drag"].is_null(), "the header drag reads card {} and pane drag {} (presses {})", dragging["card_drag"], dragging["sidebar"]["pane_drag"], dragging["presses"]);
    draw(window, Some(output.join("client-popped-card-moving.png")), cx)?;
    native.call(json!({"op":"post_mouse","kind":"up","point":[header_at[0] + moved_by[0], header_at[1] + moved_by[1]]}));
    let want = [card_before[0] + moved_by[0], card_before[1] + moved_by[1], card_before[2], card_before[3]];
    let card_state = until!("the card moved by its header", |s: &Value| s["card_drag"].is_null() && near(card_now(s), want)
        && in_body(term_body(s), body_of(want)));
    let card_moved = card_now(&card_state);
    // Its corner resizes it.
    let corner = four(&card_state["cards"][0]["grip"]);
    let at = [corner[0] + corner[2] / 2., corner[1] + corner[3] / 2.];
    native.call(json!({"op":"post_mouse","kind":"down","point":at}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[at[0] + 40., at[1] + 30.]}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"up","point":[at[0] + 40., at[1] + 30.]}));
    let want = [card_moved[0], card_moved[1], card_moved[2] + 40., card_moved[3] + 30.];
    let resized = until!("the card resized by its corner", |s: &Value| s["card_drag"].is_null() && near(card_now(s), want));
    let card_resized = card_now(&resized);
    draw(window, Some(output.join("client-popped-card-moved.png")), cx)?;
    // wheel-eg4e.19.2 case 3: the release sent the card's frame to wheeld, in grid coordinates.
    let in_grid = |f: [f64; 4]| [f[0] - area[0], f[1] - area[1], f[2], f[3]];
    let listed = |stdout: &str| -> [f64; 4] {
        let rows: Value = serde_json::from_str(stdout).unwrap_or(Value::Null);
        let frame = rows.as_array().and_then(|r| r.iter().find(|r| r["pane"] == grid_c.as_str())).map(|r| r["frame"].clone()).unwrap_or(Value::Null);
        [frame["x"].as_f64().unwrap_or(-1.), frame["y"].as_f64().unwrap_or(-1.), frame["w"].as_f64().unwrap_or(-1.), frame["h"].as_f64().unwrap_or(-1.)]
    };
    let (ok, out, err) = run_pumped(&["pane", "ls", "--json"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && near(listed(&out), in_grid(card_resized)), "after the drag wheel pane ls --json lists {:?} for {grid_c}, not the card's {:?} ({err})", listed(&out), in_grid(card_resized));
    // Case 2: `wheel pane place` moves the card, and its terminal goes with it.
    let (ok, _, err) = run_pumped(&["pane", "place", &grid_c, "--frame", "40,40,400,260"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane place failed: {err}");
    let placed_at = [area[0] + 40., area[1] + 40., 400., 260.];
    let placed = until!("the card at the frame wheel pane place set", |s: &Value| near(card_now(s), placed_at)
        && in_body(term_body(s), body_of(placed_at)));
    let (ok, out, err) = run_pumped(&["pane", "ls", "--json"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok && near(listed(&out), [40., 40., 400., 260.]), "after pane place wheel pane ls --json lists {:?} ({err})", listed(&out));
    draw(window, Some(output.join("client-popped-card-placed.png")), cx)?;
    let card_placed = card_now(&placed);
    // Put it back where the person left it, through the same op, for the pop checks below.
    let back_at = in_grid(card_resized);
    let frame_arg = format!("{},{},{},{}", back_at[0], back_at[1], back_at[2], back_at[3]);
    let (ok, _, err) = run_pumped(&["pane", "place", &grid_c, "--frame", &frame_arg], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane place back failed: {err}");
    until!("the card back where it was dragged", |s: &Value| near(card_now(s), card_resized));
    let (ok, _, err) = run_pumped(&["pane", "pop", &grid_c], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane pop failed: {err}");
    let back = until!("the third pane back in the grid", |s: &Value| grid_panes(s).contains(&grid_c) && s["cards"].as_array().is_some_and(Vec::is_empty));
    ensure!(uncovered(&back["panes"][grid_a.as_str()]), "the grid browser kept holes after the card left: {}", back["panes"][grid_a.as_str()]["bridge"]["holes"]);
    // Popped again, it comes back where it was left.
    let (ok, _, err) = run_pumped(&["pane", "pop", &grid_c], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane pop again failed: {err}");
    let again = until!("the card back where it was left", |s: &Value| s["cards"].as_array().is_some_and(|c| c.len() == 1));
    ensure!(near(card_now(&again), card_resized), "popped again the card is at {:?}, not where it was left {card_resized:?}", card_now(&again));
    let (ok, _, err) = run_pumped(&["pane", "pop", &grid_c], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane pop back failed: {err}");
    until!("the third pane back in the grid again", |s: &Value| grid_panes(s).contains(&grid_c));
    let popped_card_report = json!({"pane": grid_c, "grid": area, "before": card_before, "moved": card_moved, "resized": card_resized, "placed": card_placed, "popped_again": card_now(&again),
        "grid_view_holes": holes, "card_native": card_native, "hit_inside_card": hit["pane"], "grid_mask_rects": rects});
    Ok((Run { connection, layouts, window, native, markers, output }, debug, grid, grid_a, grid_b, grid_c, a, c, menu_ids, docked, area, popped_card_report))
}

/// Drops onto and off a card, and the tray.
async fn card_drops_and_tray(run: Run, mut debug: wheel_gpui::debug::Server, bearer: String, grid: String, grid_a: String, grid_b: String, grid_c: String, area: [f64; 4], cx: &mut AsyncApp) -> Result<(Run, wheel_gpui::debug::Server, Value, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let auth: [(&str, &str); 1] = [("Authorization", &bearer)];
    macro_rules! call {
        ($method:literal, $target:expr) => {
            http(&mut debug, $method, &$target, &auth, &mut connection, &mut layouts, window, cx).await?
        };
    }
    macro_rules! state {
        () => { call!("GET", "/state").1 };
    }
    macro_rules! until {
        ($what:expr, $cond:expr) => {{
            let mut got = Value::Null;
            let mut held = false;
            for _ in 0..60 {
                pump(&mut connection, 100, &mut layouts, window, cx).await?;
                draw(window, None, cx)?;
                got = state!();
                // A frame read while the grid animates is a step of the motion, not where it ends.
                if got["grid_motion"]["moving"] != true && ($cond)(&got) {
                    held = true;
                    break;
                }
            }
            ensure!(held, "{} never happened: {}", $what, got);
            got
        }};
    }
    let grid_panes = |s: &Value| -> Vec<String> {
        s["spaces"].as_array().and_then(|a| a.iter().find(|x| x["id"] == grid.as_str())).and_then(|x| x["panes"].as_array())
            .map(|p| p.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
    };
    let frame = |s: &Value, pane: &str| -> [f64; 4] {
        let f = &s["panes"][pane]["frame"];
        [0, 1, 2, 3].map(|i| f[i].as_f64().unwrap_or(-1.))
    };
    let site_list = |s: &Value, key: &str| s["spaces"].as_array().and_then(|a| a.iter().find(|x| x["id"] == grid.as_str())).map(|x| x[key].clone()).unwrap_or_default();
    let four = |v: &Value| -> [f64; 4] { [0, 1, 2, 3].map(|i| v[i].as_f64().unwrap_or(-1.)) };
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.5);
    let card_now = |s: &Value| four(&s["cards"][0]["frame"]);
    // Drops onto and off a card (wheel-ynjo.26): the second pane dragged by its header onto the
    // card's pane docks on that pane's nearest side inside the card (the two trees never swap), and
    // the card dragged by its header to the grid's left edge lights that edge, then sends both its
    // panes to the tray. Both come back to the grid after.
    let (ok, _, err) = run_pumped(&["pane", "pop", &grid_c], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane pop for the card drops failed: {err}");
    let recarded = until!("the third pane in its card again", |s: &Value| s["cards"].as_array().is_some_and(|c| c.len() == 1) && s["panes"][grid_b.as_str()]["frame"].is_array());
    let card = card_now(&recarded);
    let b_at = frame(&recarded, &grid_b);
    let b_grip = [b_at[0] + 30., b_at[1] + 11.];
    let in_card = |p: [f64; 2], f: [f64; 4]| p[0] >= f[0] && p[0] <= f[0] + f[2] && p[1] >= f[1] && p[1] <= f[1] + f[3];
    ensure!(!in_card(b_grip, card), "the second pane's header at {b_grip:?} is under the card {card:?}");
    let onto = [card[0] + 20., card[1] + card[3] * 0.5];
    native.call(json!({"op":"post_mouse","kind":"down","point":b_grip}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[b_grip[0] + 20., b_grip[1] + 20.]}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":onto}));
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let over_card = state!();
    let c_at = frame(&over_card, &grid_c);
    ensure!(over_card["sidebar"]["pane_drag"]["drop"] == json!({"target": grid_c, "zone": "left"}), "the drag onto the card's pane at {onto:?} reads {} (card {card:?})", over_card["sidebar"]["pane_drag"]);
    ensure!(over_card["grid_drop_highlight"] == json!([c_at[0], c_at[1], c_at[2] * 0.5, c_at[3]]), "the dock onto the card lights {}, not the left half of {c_at:?}", over_card["grid_drop_highlight"]);
    draw(window, Some(output.join("client-card-dock.png")), cx)?;
    native.call(json!({"op":"post_mouse","kind":"up","point":onto}));
    let docked_in_card = until!("the second pane docked left of the third in the card", |s: &Value| site_list(s, "popped") == json!([grid_b, grid_c])
        && s["cards"].as_array().is_some_and(|c| c.len() == 1 && c[0]["panes"] == json!([grid_b, grid_c])));
    let (b_in, c_in) = (frame(&docked_in_card, &grid_b), frame(&docked_in_card, &grid_c));
    ensure!(b_in[0] < c_in[0] && b_in[1] == c_in[1] && !grid_panes(&docked_in_card).contains(&grid_b), "in the card the second pane is at {b_in:?} and the third at {c_in:?}");
    // wheel-f6y5.13: a card of two panes has a strip along its top that moves it, and its panes
    // fill the card below it; each pane's header drags that pane, here out of the card into the grid.
    let card = card_now(&docked_in_card);
    let strip = four(&docked_in_card["cards"][0]["strip"]);
    let strip_h = f64::from(wheel_gpui::popped::STRIP);
    ensure!(near(strip, [card[0], card[1], card[2], strip_h]) && (b_in[1] - (card[1] + strip_h)).abs() < 0.5,
        "the two-pane card {card:?} has strip {} and its panes start at y {}", docked_in_card["cards"][0]["strip"], b_in[1]);
    let a_at = frame(&docked_in_card, &grid_a);
    let out_to = [a_at[0] + 20., a_at[1] + a_at[3] * 0.5];
    ensure!(!in_card(out_to, card), "the grid pane's left side at {out_to:?} is under the card {card:?}");
    let b_head = [b_in[0] + 30., b_in[1] + 11.];
    native.call(json!({"op":"post_mouse","kind":"down","point":b_head}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[b_head[0] + 20., b_head[1] + 20.]}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":out_to}));
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let dragging_out = state!();
    ensure!(dragging_out["card_drag"].is_null() && dragging_out["sidebar"]["pane_drag"]["drop"] == json!({"target": grid_a, "zone": "left"}),
        "the header of the card's pane dragged to {out_to:?} reads card drag {} and pane drag {}", dragging_out["card_drag"], dragging_out["sidebar"]["pane_drag"]);
    draw(window, Some(output.join("client-card-pane-out.png")), cx)?;
    native.call(json!({"op":"post_mouse","kind":"up","point":out_to}));
    let out_of_card = until!("the second pane docked left of the grid's browser, the third alone in its card", |s: &Value| grid_panes(s).contains(&grid_b)
        && s["cards"].as_array().is_some_and(|c| c.len() == 1 && c[0]["panes"] == json!([grid_c]) && c[0]["strip"].is_null()));
    let (b_out, a_out) = (frame(&out_of_card, &grid_b), frame(&out_of_card, &grid_a));
    ensure!(b_out[0] < a_out[0] && b_out[1] == a_out[1], "out of the card the second pane is at {b_out:?} and the grid browser at {a_out:?}");
    let pane_out_report = json!({"strip": strip, "drop": dragging_out["sidebar"]["pane_drag"]["drop"], "card_panes_after": out_of_card["cards"][0]["panes"], "b": b_out, "a": a_out});
    // Docked into the card again for the strip's drag below.
    let card = card_now(&out_of_card);
    let b_grip = [b_out[0] + 30., b_out[1] + 11.];
    ensure!(!in_card(b_grip, card), "the second pane's header at {b_grip:?} is under the card {card:?}");
    let onto = [card[0] + 20., card[1] + card[3] * 0.5];
    native.call(json!({"op":"post_mouse","kind":"down","point":b_grip}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[b_grip[0] + 20., b_grip[1] + 20.]}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":onto}));
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"up","point":onto}));
    let docked_in_card = until!("the second pane docked in the card again", |s: &Value| s["cards"].as_array().is_some_and(|c| c.len() == 1 && c[0]["panes"] == json!([grid_b, grid_c])));
    // The card's strip dragged to the grid's left edge.
    let card = card_now(&docked_in_card);
    let head = [card[0] + 40., card[1] + strip_h / 2.];
    let edge_at = [area[0] + 6., head[1]];
    native.call(json!({"op":"post_mouse","kind":"down","point":head}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    for step in 1..=4 {
        let k = f64::from(step) / 4.;
        native.call(json!({"op":"post_mouse","kind":"drag","point":[head[0] + (edge_at[0] - head[0]) * k, head[1]]}));
        pump(&mut connection, 60, &mut layouts, window, cx).await?;
    }
    let bar = [area[0], area[1], f64::from(wheel_gpui::popped::EDGE_BAR), area[3]];
    let at_edge = until!("the left edge lit with the card held over it", |s: &Value| s["card_drag"]["edge"] == "left" && near(four(&s["edge_bar"]), bar)
        && grid_panes(s).iter().any(|p| s["panes"][p.as_str()]["bridge"]["holes"].as_array().is_some_and(|h| h.iter().any(|r| near(four(r), bar)))));
    draw(window, Some(output.join("client-card-edge.png")), cx)?;
    native.call(json!({"op":"post_mouse","kind":"up","point":edge_at}));
    let to_tray = until!("both card panes in the tray", |s: &Value| s["cards"].as_array().is_some_and(Vec::is_empty) && s["edge_bar"].is_null()
        && site_list(s, "backgrounded").as_array().is_some_and(|b| b.len() == 2 && b.contains(&json!(grid_b)) && b.contains(&json!(grid_c))));
    let card_drops_report = json!({"dock": over_card["sidebar"]["pane_drag"]["drop"], "dock_highlight": over_card["grid_drop_highlight"], "card_panes": docked_in_card["cards"][0]["panes"],
        "edge": at_edge["card_drag"]["edge"], "edge_bar": at_edge["edge_bar"], "backgrounded": site_list(&to_tray, "backgrounded"), "tray_chip": to_tray["tray"]["chip"], "pane_out": pane_out_report});
    for pane in [&grid_b, &grid_c] {
        let (ok, _, err) = run_pumped(&["pane", "background", pane], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "wheel pane background {pane} back to the grid failed: {err}");
    }
    until!("both panes back in the grid", |s: &Value| grid_panes(s).contains(&grid_b) && grid_panes(s).contains(&grid_c) && s["tray"]["chip"].is_null());
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_c}&item=background"));
    ensure!(code == 200, "background got {code}");
    // The tray (wheel-ynjo.8.5): the chip at its place half way down the grid's right edge, cut out of the
    // grid's browser; a click opens its list, a drag pins it to another edge, a row brings the pane back.
    let trayed = until!("the third pane backgrounded with the tray chip shown", |s: &Value| site_list(s, "backgrounded") == json!([grid_c]) && s["tray"]["chip"].is_array());
    let chip = four(&trayed["tray"]["chip"]);
    ensure!(trayed["tray"]["place"] == "right" && trayed["tray"]["anchor"] == "middle" && trayed["tray"]["rows"][0]["pane"] == grid_c.as_str() && trayed["tray"]["rows"][0]["title"] == "Terminal" && trayed["tray"]["open"] == false,
        "the tray reads {}", trayed["tray"]);
    let (_, geometry) = call!("GET", "/geometry");
    let viewport_h = geometry["viewport"][1].as_f64().unwrap_or_default();
    ensure!((chip[0] + chip[2] + 8. - (area[0] + area[2])).abs() < 0.5 && (chip[1] + chip[3] / 2. - viewport_h / 2.).abs() < 0.5,
        "the chip {chip:?} is not half way down the grid's right edge {area:?} in a window {viewport_h} high");
    let tray_holes = until!("the chip cut out of the grid browser", |s: &Value| matches!(covers(&s["panes"][grid_a.as_str()]).as_slice(), [h] if near(four(h), chip)));
    let chip_hit = native.call(json!({"op":"hit","point":[chip[0] + chip[2] / 2., chip[1] + chip[3] / 2.]}));
    ensure!(chip_hit["pane"].is_null(), "a press on the chip lands in pane {}, not on the chip", chip_hit["pane"]);
    let centre = |r: [f64; 4]| [r[0] + r[2] / 2., r[1] + r[3] / 2.];
    let click_at = |at: [f64; 2]| {
        native.call(json!({"op":"post_mouse","kind":"down","point":at}));
        native.call(json!({"op":"post_mouse","kind":"up","point":at}));
    };
    click_at(centre(chip));
    let listed = until!("the tray list open", |s: &Value| s["tray"]["open"] == true && s["tray"]["list"].is_array());
    let list = four(&listed["tray"]["list"]);
    ensure!(list[0] + list[2] <= chip[0] + 0.5, "the list {list:?} does not open left of the chip {chip:?}");
    let list_holes = until!("the list cut out of the grid browser", |s: &Value| matches!(covers(&s["panes"][grid_a.as_str()]).as_slice(), [_, h] if near(four(h), list)));
    draw(window, Some(output.join("client-tray-list.png")), cx)?;
    let (code, escaped) = call!("POST", "/key?keys=escape");
    ensure!(code == 200 && escaped["taken"] == true, "Esc did not close the tray list: {escaped}");
    until!("the tray list closed by Esc", |s: &Value| s["tray"]["open"] == false);
    // A press inside the grid browser's native view closes the tray list, the pane menu and the
    // space menu (wheel-ynjo.27): the press goes to the native view alone, never GPUI's drawing.
    let in_view = { let f = frame(&listed, &grid_a); [f[0] + 30., f[1] + f[3] - 30.] };
    let view_hit = native.call(json!({"op":"hit","point":in_view}));
    ensure!(view_hit["pane"] == grid_a.as_str(), "a press at {in_view:?} lands in {view_hit}, not the grid browser");
    let press_view = |what: &str| -> Result<Value> {
        let down = native.call(json!({"op":"post_mouse","kind":"down","point":in_view}));
        native.call(json!({"op":"post_mouse","kind":"up","point":in_view}));
        ensure!(down["target"] == view_hit["class"], "the press with the {what} open went to {}, not the browser's {}", down["target"], view_hit["class"]);
        Ok(down["target"].clone())
    };
    click_at(centre(chip));
    until!("the tray list open again for the native view press", |s: &Value| s["tray"]["open"] == true);
    let press_target = press_view("tray list")?;
    until!("the tray list closed by a press in the native view", |s: &Value| s["tray"]["open"] == false);
    draw(window, Some(output.join("client-tray-native-press.png")), cx)?;
    let (code, _) = call!("POST", format!("/panemenu?action=open&pane={grid_a}&x=420&y=120"));
    ensure!(code == 200 && state!()["pane_menu"]["pane"] == grid_a.as_str(), "the pane menu did not open for the native view press");
    press_view("pane menu")?;
    until!("the pane menu closed by a press in the native view", |s: &Value| s["pane_menu"].is_null());
    let (code, _) = call!("POST", format!("/spacemenu?space={grid}"));
    ensure!(code == 200 && state!()["space_menu"]["space"] == grid.as_str(), "the space menu did not open for the native view press");
    press_view("space menu")?;
    until!("the space menu closed by a press in the native view", |s: &Value| s["space_menu"].is_null());
    // A drag to the grid's top edge pins the chip there.
    let from = centre(chip);
    let to = [area[0] + area[2] * 0.5, area[1] + 20.];
    native.call(json!({"op":"post_mouse","kind":"down","point":from}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[from[0] - 30., from[1] - 30.]}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":to}));
    pump(&mut connection, 100, &mut layouts, window, cx).await?;
    let mid_drag = state!();
    ensure!(mid_drag["tray"]["dragging"] == true && mid_drag["tray"]["open"] == false, "mid-drag the tray reads {}", mid_drag["tray"]);
    native.call(json!({"op":"post_mouse","kind":"up","point":to}));
    let moved_tray = until!("the chip pinned to the top edge", |s: &Value| s["tray"]["place"] == "up" && s["tray"]["dragging"].is_null());
    let moved_chip = four(&moved_tray["tray"]["chip"]);
    ensure!((moved_chip[1] - (area[1] + 8.)).abs() < 0.5 && (centre(moved_chip)[0] - to[0]).abs() < 0.5 && moved_tray["tray"]["open"] == false,
        "the dragged chip sits at {moved_chip:?}, not on the top edge at {to:?}");
    click_at(centre(moved_chip));
    let below = until!("the list open below the moved chip", |s: &Value| s["tray"]["open"] == true);
    let below_list = four(&below["tray"]["list"]);
    ensure!(below_list[1] >= moved_chip[1] + moved_chip[3], "the list {below_list:?} does not open below the chip {moved_chip:?}");
    draw(window, Some(output.join("client-tray-moved.png")), cx)?;
    // Its row's pop-out button pops the pane out; Background puts it back in the tray.
    click_at(centre(four(&below["tray"]["rows"][0]["pop"])));
    until!("the tray's pop-out button popped the pane", |s: &Value| site_list(s, "popped") == json!([grid_c]) && s["tray"]["chip"].is_null() && s["tray"]["open"] == false);
    let (ok, _, err) = run_pumped(&["pane", "background", &grid_c], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane background failed: {err}");
    let again = until!("the pane back in the tray", |s: &Value| site_list(s, "backgrounded") == json!([grid_c]) && s["tray"]["chip"].is_array());
    click_at(centre(four(&again["tray"]["chip"])));
    let reopened = until!("the tray list open again", |s: &Value| s["tray"]["open"] == true);
    click_at(centre(four(&reopened["tray"]["rows"][0]["frame"])));
    let back_from_tray = until!("the row brought the pane back to the grid", |s: &Value| grid_panes(s).contains(&grid_c) && s["panes"][grid_c.as_str()]["site"] == "grid" && s["tray"]["chip"].is_null());
    ensure!(uncovered(&back_from_tray["panes"][grid_a.as_str()]), "the grid browser kept holes after the chip went: {}", back_from_tray["panes"][grid_a.as_str()]["bridge"]["holes"]);
    let tray_report = json!({"chip": chip, "list": list, "grid_view_holes": tray_holes["panes"][grid_a.as_str()]["bridge"]["holes"], "with_list": list_holes["panes"][grid_a.as_str()]["bridge"]["holes"],
        "moved_place": moved_tray["tray"]["place"], "moved_chip": moved_chip, "list_below": below_list, "row": reopened["tray"]["rows"][0],
        "native_view_press": {"at": in_view, "target": press_target, "closed": ["tray list", "pane menu", "space menu"]}});
    // The first pane a shell again, its size sent, for the zoom and header checks after.
    let (ok, _, err) = run_pumped(&["pane", "kind", &grid_a, "terminal"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane kind {grid_a} terminal failed: {err}");
    until!("the first pane a terminal again with its size sent", |s: &Value| s["panes"][grid_a.as_str()]["native"] == false
        && s["panes"][grid_a.as_str()]["terminal"]["attached"] == true && !sent_grids(s, &grid_a).is_empty());
    Ok((Run { connection, layouts, window, native, markers, output }, debug, card_drops_report, tray_report))
}

/// Zoom and grid motion, Reduce Motion, and a layout change while zoomed.
async fn zoom(run: Run, mut debug: wheel_gpui::debug::Server, bearer: String, grid: String, grid_a: String, grid_b: String, grid_c: String, cli: String, cx: &mut AsyncApp) -> Result<(Run, wheel_gpui::debug::Server, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let auth: [(&str, &str); 1] = [("Authorization", &bearer)];
    macro_rules! call {
        ($method:literal, $target:expr) => {
            http(&mut debug, $method, &$target, &auth, &mut connection, &mut layouts, window, cx).await?
        };
    }
    macro_rules! state {
        () => { call!("GET", "/state").1 };
    }
    macro_rules! until {
        ($what:expr, $cond:expr) => {{
            let mut got = Value::Null;
            let mut held = false;
            for _ in 0..60 {
                pump(&mut connection, 100, &mut layouts, window, cx).await?;
                draw(window, None, cx)?;
                got = state!();
                // A frame read while the grid animates is a step of the motion, not where it ends.
                if got["grid_motion"]["moving"] != true && ($cond)(&got) {
                    held = true;
                    break;
                }
            }
            ensure!(held, "{} never happened: {}", $what, got);
            got
        }};
    }
    // A motion's frame mid-way: the check holds the grid's motion clock at a fraction of its
    // length (`Client::motion_hold`) before the step that starts it, and this waits for the motion.
    macro_rules! held_motion {
        ($what:expr) => {{
            let mut got = Value::Null;
            for _ in 0..60 {
                pump(&mut connection, 100, &mut layouts, window, cx).await?;
                draw(window, None, cx)?;
                got = state!();
                if got["grid_motion"]["moving"] == true {
                    break;
                }
            }
            ensure!(got["grid_motion"]["moving"] == true, "{} never started a motion: {}", $what, got["grid_motion"]);
            got
        }};
    }
    let hold_motion = |at: Option<f32>, cx: &mut AsyncApp| window.update(cx, |c, _, _| c.motion_hold = at);
    let grid_panes = |s: &Value| -> Vec<String> {
        s["spaces"].as_array().and_then(|a| a.iter().find(|x| x["id"] == grid.as_str())).and_then(|x| x["panes"].as_array())
            .map(|p| p.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
    };
    let frame = |s: &Value, pane: &str| -> [f64; 4] {
        let f = &s["panes"][pane]["frame"];
        [0, 1, 2, 3].map(|i| f[i].as_f64().unwrap_or(-1.))
    };
    let four = |v: &Value| -> [f64; 4] { [0, 1, 2, 3].map(|i| v[i].as_f64().unwrap_or(-1.)) };
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.5);
    let centre = |r: [f64; 4]| [r[0] + r[2] / 2., r[1] + r[3] / 2.];
    // Zoom and grid motion (wheel-ynjo.8.2): the header's zoom button grows the first pane over
    // the grid while the others slide out past their nearest edge, slowed ten times by
    // WHEEL_SLOW_ANIMATIONS so a frame mid-way can be read. Its terminal sends no resize until the
    // motion ends, then one. The zoom button puts the grid back, and ⇧⌘↩ zooms again.
    let zoom_area = four(&json!(window.update(cx, |c, _, _| { let r = c.grid_area(); [r.x, r.y, r.w, r.h] })?));
    let before_zoom = state!();
    let a_from = frame(&before_zoom, &grid_a);
    let sent = |s: &Value| sent_grids(s, &grid_a);
    let sent_before = sent(&before_zoom).len();
    let zoom_button = before_zoom["panes"][grid_a.as_str()]["header_buttons"]["zoom"].clone();
    ensure!(zoom_button["enabled"] == true && zoom_button["on"] == false && before_zoom["grid_motion"]["zoomed"].is_null(), "the zoom button reads {zoom_button} before a zoom");
    // SAFETY: only the main thread reads the variable (`motion::duration`), and this runs on it.
    unsafe { std::env::set_var("WHEEL_SLOW_ANIMATIONS", "10") };
    hold_motion(Some(0.3), cx)?;
    let zoom_at = centre(four(&zoom_button["frame"]));
    native.call(json!({"op":"post_mouse","kind":"down","point":zoom_at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":zoom_at}));
    let mid = held_motion!("the zoom button");
    draw(window, Some(output.join("client-grid-zoom-mid.png")), cx)?;
    let a_mid = frame(&mid, &grid_a);
    ensure!(mid["grid_motion"]["zoomed"] == grid_a.as_str() && mid["grid_motion"]["resizes_held"] == true && mid["grid_motion"]["length_ms"] == 2200,
        "held at 0.3 of its length the zoom's motion reads {}", mid["grid_motion"]);
    let held_progress = mid["grid_motion"]["progress"].as_f64().unwrap_or(-1.);
    ensure!((held_progress - 0.561).abs() < 0.01, "held at 0.3 of its length the zoom reads progress {held_progress}, not 0.561");
    // Each side the pane does not already fill grows part of the way; at least one does.
    let between = |i: usize| a_from[i] >= zoom_area[i] - 1. || (a_mid[i] > a_from[i] + 1. && a_mid[i] < zoom_area[i] - 1.);
    let grows = a_from[2] < zoom_area[2] - 1. || a_from[3] < zoom_area[3] - 1.;
    ensure!(grows && between(2) && between(3), "mid-zoom the first pane is {a_mid:?}, not between {a_from:?} and the grid {zoom_area:?}");
    ensure!(sent(&mid).len() == sent_before, "the terminal sent a resize mid-zoom: {:?}", sent(&mid));
    hold_motion(None, cx)?;
    let zoomed = until!("the zoom finished and the terminal's size sent", |s: &Value| s["grid_motion"]["resizes_held"] == false && sent(s).len() > sent_before);
    let apart = |f: [f64; 4], a: [f64; 4]| f[0] >= a[0] + a[2] || a[0] >= f[0] + f[2] || f[1] >= a[1] + a[3] || a[1] >= f[1] + f[3];
    ensure!(near(frame(&zoomed, &grid_a), zoom_area), "the zoomed pane is {:?}, not the grid {zoom_area:?}", frame(&zoomed, &grid_a));
    for pane in [&grid_b, &grid_c] {
        ensure!(apart(frame(&zoomed, pane), zoom_area), "{pane} is at {:?}, inside the grid {zoom_area:?} while another is zoomed", frame(&zoomed, pane));
    }
    let (grids, sent_now) = (zoomed["panes"][grid_a.as_str()]["terminal"]["grids"].clone(), sent(&zoomed));
    ensure!(sent_now.len() == sent_before + 1 && grids.as_array().and_then(|g| g.last()) == sent_now.last(), "the zoom sent {:?} after {sent_before}, the terminal's last grid is {:?}", sent_now, grids.as_array().and_then(|g| g.last()));
    let unzoom_button = &zoomed["panes"][grid_a.as_str()]["header_buttons"]["zoom"];
    ensure!(unzoom_button["on"] == true && unzoom_button["label"] == "Restore Pane (⇧⌘↩)", "the zoomed pane's button reads {unzoom_button}");
    draw(window, Some(output.join("client-grid-zoomed.png")), cx)?;
    // Only the zoom button zooms: a double-click on the header beside the title leaves the
    // zoom alone and starts no drag; the title's text renames (wheel-9v76).
    let beside_title = |cx: &mut AsyncApp| -> Result<[f64; 2]> {
        let b = window.update(cx, |c, _, _| c.control_bounds(&grid_a, "pane-handle"))?.ok_or_else(|| anyhow::anyhow!("{grid_a}'s handle was not drawn"))?;
        Ok([f64::from(b.0 + b.2) + 20., f64::from(b.1 + b.3 / 2.)])
    };
    let header_at = beside_title(cx)?;
    for clicks in [1, 2] {
        native.call(json!({"op":"post_mouse","kind":"down","point":header_at,"clicks":clicks}));
        native.call(json!({"op":"post_mouse","kind":"up","point":header_at,"clicks":clicks}));
    }
    pump(&mut connection, 300, &mut layouts, window, cx).await?;
    let still_zoomed = state!();
    ensure!(still_zoomed["grid_motion"]["zoomed"] == grid_a.as_str() && still_zoomed["sidebar"]["pane_drag"].is_null(),
        "a double-click on the header beside the title read zoomed {} and drag {}", still_zoomed["grid_motion"]["zoomed"], still_zoomed["sidebar"]["pane_drag"]);
    let unzoom_at = centre(four(&unzoom_button["frame"]));
    native.call(json!({"op":"post_mouse","kind":"down","point":unzoom_at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":unzoom_at}));
    let unzoomed = until!("the zoom button put the grid back", |s: &Value| s["grid_motion"]["zoomed"].is_null() && s["grid_motion"]["moving"] != true && near(frame(s, &grid_a), a_from));
    ensure!(unzoomed["sidebar"]["pane_drag"].is_null() && unzoomed["panes"][grid_c.as_str()]["visible"] == true, "after the unzoom the drag reads {} and the third pane {}", unzoomed["sidebar"]["pane_drag"], unzoomed["panes"][grid_c.as_str()]["visible"]);
    unsafe { std::env::remove_var("WHEEL_SLOW_ANIMATIONS") };
    // A double-click on the title's text names the pane, and leaves the grid alone.
    let text_at = window.update(cx, |c, _, _| c.control_bounds(&grid_a, "pane-title"))?.map(|b| [f64::from(b.0) + 4., f64::from(b.1 + b.3 / 2.)]).ok_or_else(|| anyhow::anyhow!("{grid_a}'s title was not drawn"))?;
    for clicks in [1, 2] {
        native.call(json!({"op":"post_mouse","kind":"down","point":text_at,"clicks":clicks}));
        native.call(json!({"op":"post_mouse","kind":"up","point":text_at,"clicks":clicks}));
    }
    let renaming = until!("a double-click on the title's text began a rename", |s: &Value| s["grid_motion"]["zoomed"].is_null() && s["grid_motion"]["moving"] != true);
    ensure!(window.update(cx, |c, _, _| c.rename.as_ref().and_then(|r| r.pane.clone()))?.as_deref() == Some(grid_a.as_str()), "a double-click on {grid_a}'s title text began no rename: zoomed {}", renaming["grid_motion"]["zoomed"]);
    window.update(cx, |c, _, _| c.cancel_rename())?;
    // The zoom button again, at normal speed; then ⇧⌘↩ puts the grid back and zooms again.
    draw(window, None, cx)?;
    let zoom_again = centre(four(&state!()["panes"][grid_a.as_str()]["header_buttons"]["zoom"]["frame"]));
    native.call(json!({"op":"post_mouse","kind":"down","point":zoom_again}));
    native.call(json!({"op":"post_mouse","kind":"up","point":zoom_again}));
    let clicked_zoom = until!("the zoom button zoomed the pane", |s: &Value| s["grid_motion"]["zoomed"] == grid_a.as_str() && s["grid_motion"]["moving"] != true && near(frame(s, &grid_a), zoom_area));
    let normal_ms = clicked_zoom["grid_motion"]["length_ms"].clone();
    ensure!(normal_ms == 220, "the motion lasts {normal_ms} ms with WHEEL_SLOW_ANIMATIONS unset");
    for (zoomed_after, what) in [(false, "⇧⌘↩ put the grid back"), (true, "⇧⌘↩ zoomed the focused pane")] {
        let (code, keyed) = call!("POST", "/key?keys=shift%2Bcmd%2Benter");
        ensure!(code == 200 && keyed["taken"] == true, "⇧⌘↩ got {code} {keyed}");
        until!(what, |s: &Value| if zoomed_after { s["grid_motion"]["zoomed"] == grid_a.as_str() && near(frame(s, &grid_a), zoom_area) } else { s["grid_motion"]["zoomed"].is_null() && near(frame(s, &grid_a), a_from) });
    }
    // A split ends the zoom: its new pane would sit hidden behind the zoomed one.
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_a}&item=split-right"));
    ensure!(code == 200, "split-right got {code}");
    let split_unzoomed = until!("the split ended the zoom", |s: &Value| grid_panes(s).len() == 4 && s["grid_motion"]["zoomed"].is_null());
    let grid_d = grid_panes(&split_unzoomed).into_iter().find(|p| ![&grid_a, &grid_b, &grid_c].contains(&p)).unwrap_or_default();
    let (ok, _, err) = run_pumped(&["pane", "close", &grid_d], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane close {grid_d} failed: {err}");
    until!("the split's pane closed", |s: &Value| grid_panes(s).len() == 3);
    let motions: Vec<Value> = state!()["log"].as_array().map(|l| l.iter().filter(|x| x.as_str().is_some_and(|t| t.contains("grid motion: ") && !t.ends_with("done"))).cloned().collect()).unwrap_or_default();
    ensure!(motions.iter().any(|m| m.as_str().is_some_and(|t| t.contains("grid motion: layout"))), "no layout change animated: {motions:?}");
    let zoom_report = json!({"area": zoom_area, "from": a_from, "mid": a_mid, "mid_progress": mid["grid_motion"]["progress"], "zoomed": frame(&zoomed, &grid_a),
        "slid_out": [frame(&zoomed, &grid_b), frame(&zoomed, &grid_c)], "sent_grids": sent_now, "grids": grids, "normal_ms": normal_ms, "motions": motions});
    // Reduce Motion (wheel-ynjo.8.6), stood in for by `appkit::motion::stand_in`: the zoom grows the
    // first pane over the others, which keep their frames and fade, their views hidden by the end;
    // the unzoom fades them back. Slowed ten times again so a frame mid-way can be read.
    let reduced = cx.update(|cx| wheel_gpui::appkit::motion::stand_in(Some(true), cx));
    ensure!(reduced, "the Reduce Motion stand-in left motion on");
    let still = until!("the view heard Reduce Motion on", |s: &Value| s["grid_motion"]["reduce_motion"] == true);
    let (b_from, c_from) = (frame(&still, &grid_b), frame(&still, &grid_c));
    let still_button = four(&still["panes"][grid_a.as_str()]["header_buttons"]["zoom"]["frame"]);
    unsafe { std::env::set_var("WHEEL_SLOW_ANIMATIONS", "10") };
    hold_motion(Some(0.3), cx)?;
    for kind in ["down", "up"] {
        native.call(json!({"op":"post_mouse","kind":kind,"point":centre(still_button)}));
    }
    let rmid = held_motion!("the zoom button under Reduce Motion");
    draw(window, Some(output.join("client-grid-zoom-reduced-mid.png")), cx)?;
    let opacity = |s: &Value, p: &str| s["panes"][p]["opacity"].as_f64().unwrap_or(-1.);
    // A native view fades and hides with its pane; a pane GPUI draws (the third, a terminal) is its opacity.
    let alpha = |s: &Value, p: &str| if s["panes"][p]["native"] == true { s["panes"][p]["bridge"]["alpha"].as_f64().unwrap_or(-1.) } else { opacity(s, p) };
    let hidden = |s: &Value, p: &str| if s["panes"][p]["native"] == true { s["panes"][p]["bridge"]["hidden"] == true } else { opacity(s, p) == 0. };
    ensure!(rmid["grid_motion"]["zoomed"] == grid_a.as_str(), "held at 0.3 of its length the reduced zoom's motion reads {}", rmid["grid_motion"]);
    ensure!(near(frame(&rmid, &grid_b), b_from) && near(frame(&rmid, &grid_c), c_from), "mid reduced zoom the others moved: {:?} {:?} from {b_from:?} {c_from:?}", frame(&rmid, &grid_b), frame(&rmid, &grid_c));
    let (o_mid, a_mid_alpha) = (opacity(&rmid, &grid_c), alpha(&rmid, &grid_c));
    ensure!(o_mid > 0.05 && o_mid < 0.95 && (a_mid_alpha - o_mid).abs() < 0.2 && !hidden(&rmid, &grid_c),
        "mid reduced zoom the third pane draws at {o_mid}, its view at alpha {a_mid_alpha}: {}", rmid["panes"][grid_c.as_str()]["bridge"]);
    hold_motion(None, cx)?;
    let rzoomed = until!("the reduced zoom finished", |s: &Value| s["grid_motion"]["moving"] == false && s["grid_motion"]["resizes_held"] == false && near(frame(s, &grid_a), zoom_area));
    for pane in [&grid_b, &grid_c] {
        ensure!(opacity(&rzoomed, pane) == 0., "{pane} draws at {} after the reduced zoom", opacity(&rzoomed, pane));
    }
    ensure!(near(frame(&rzoomed, &grid_b), b_from) && near(frame(&rzoomed, &grid_c), c_from) && hidden(&rzoomed, &grid_c),
        "after the reduced zoom the others are at {:?} {:?}, the third view {}", frame(&rzoomed, &grid_b), frame(&rzoomed, &grid_c), rzoomed["panes"][grid_c.as_str()]["bridge"]);
    draw(window, Some(output.join("client-grid-zoomed-reduced.png")), cx)?;
    // A layout change while zoomed starts a layout motion, which is no fade: the covered panes stay out.
    let zsplit = window.update(cx, |c, _, _| c.splits_to(&grid_c))?.into_iter().next().ok_or_else(|| anyhow::anyhow!("the third pane has no split above it"))?;
    let set_ratio = |ratio: f64| -> Result<()> {
        let out = std::process::Command::new(&cli)
            .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "pane", "ratio", &zsplit.id, &ratio.to_string()]).output()?;
        ensure!(out.status.success(), "pane ratio {} {ratio}: {}", zsplit.id, String::from_utf8_lossy(&out.stderr));
        Ok(())
    };
    hold_motion(Some(0.3), cx)?;
    set_ratio(if zsplit.ratio > 0.45 { 0.35 } else { 0.55 })?;
    let laid = held_motion!("the new ratio of the zoomed grid");
    ensure!(opacity(&laid, &grid_c) == 0. && hidden(&laid, &grid_c),
        "a layout change while zoomed showed the third pane at {}: {} {}", opacity(&laid, &grid_c), laid["grid_motion"], laid["panes"][grid_c.as_str()]["bridge"]);
    hold_motion(None, cx)?;
    until!("the layout motion ended", |s: &Value| s["grid_motion"]["moving"] == false);
    set_ratio(zsplit.ratio)?;
    until!("the ratio went back", |s: &Value| s["grid_motion"]["moving"] == false && near(frame(s, &grid_c), c_from) && opacity(s, &grid_c) == 0.);
    let unzoom_at = four(&rzoomed["panes"][grid_a.as_str()]["header_buttons"]["zoom"]["frame"]);
    for kind in ["down", "up"] {
        native.call(json!({"op":"post_mouse","kind":kind,"point":centre(unzoom_at)}));
    }
    pump(&mut connection, 600, &mut layouts, window, cx).await?;
    let rback = state!();
    let o_back = opacity(&rback, &grid_c);
    ensure!(rback["grid_motion"]["zoomed"].is_null() && o_back > 0.05 && o_back < 0.95 && !hidden(&rback, &grid_c),
        "600 ms into the reduced unzoom the third pane draws at {o_back}: {} {}", rback["grid_motion"], rback["panes"][grid_c.as_str()]["bridge"]);
    let rdone = until!("the reduced unzoom finished", |s: &Value| s["grid_motion"]["moving"] == false && near(frame(s, &grid_a), a_from));
    ensure!(opacity(&rdone, &grid_c) == 1. && alpha(&rdone, &grid_c) == 1. && !hidden(&rdone, &grid_c),
        "after the reduced unzoom the third pane draws at {}, its view {}", opacity(&rdone, &grid_c), rdone["panes"][grid_c.as_str()]["bridge"]);
    unsafe { std::env::remove_var("WHEEL_SLOW_ANIMATIONS") };
    cx.update(|cx| wheel_gpui::appkit::motion::stand_in(None, cx));
    let mut zoom_report = zoom_report;
    zoom_report["reduced"] = json!({"others": [b_from, c_from], "mid": {"progress": rmid["grid_motion"]["progress"], "opacity": o_mid, "alpha": a_mid_alpha, "zoomed_pane": frame(&rmid, &grid_a)},
        "zoomed": {"opacity": opacity(&rzoomed, &grid_c), "hidden": hidden(&rzoomed, &grid_c)}, "unzoom_mid_opacity": o_back});
    Ok((Run { connection, layouts, window, native, markers, output }, debug, zoom_report))
}

/// The pane header's layout and ⋯ menu, Move to Space… into a new space, and the debug report.
async fn pane_header(run: Run, mut debug: wheel_gpui::debug::Server, bearer: String, grid: String, grid_a: String, grid_b: String, cli: String, fixture_space: String, cx: &mut AsyncApp) -> Result<(Run, wheel_gpui::debug::Server, Value, String)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let auth: [(&str, &str); 1] = [("Authorization", &bearer)];
    macro_rules! call {
        ($method:literal, $target:expr) => {
            http(&mut debug, $method, &$target, &auth, &mut connection, &mut layouts, window, cx).await?
        };
    }
    macro_rules! state {
        () => { call!("GET", "/state").1 };
    }
    macro_rules! until {
        ($what:expr, $cond:expr) => {{
            let mut got = Value::Null;
            let mut held = false;
            for _ in 0..60 {
                pump(&mut connection, 100, &mut layouts, window, cx).await?;
                draw(window, None, cx)?;
                got = state!();
                // A frame read while the grid animates is a step of the motion, not where it ends.
                if got["grid_motion"]["moving"] != true && ($cond)(&got) {
                    held = true;
                    break;
                }
            }
            ensure!(held, "{} never happened: {}", $what, got);
            got
        }};
    }
    let grid_panes = |s: &Value| -> Vec<String> {
        s["spaces"].as_array().and_then(|a| a.iter().find(|x| x["id"] == grid.as_str())).and_then(|x| x["panes"].as_array())
            .map(|p| p.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
    };
    let frame = |s: &Value, pane: &str| -> [f64; 4] {
        let f = &s["panes"][pane]["frame"];
        [0, 1, 2, 3].map(|i| f[i].as_f64().unwrap_or(-1.))
    };
    // The header's layout (wheel-ynjo.8.4.1): a placement moves a control from the bar to the
    // menu or out of both, Reset puts it back, and a pane narrowed by every split above it
    // drops controls group by group, its ⋯ menu offering each one dropped, until widened again.
    let strings = |v: &Value| -> Vec<String> { v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().or_else(|| x["id"].as_str()).map(str::to_owned)).collect()).unwrap_or_default() };
    let wide = state!();
    let header_kind = wide["panes"][grid_a.as_str()]["kind"].as_str().unwrap_or_default().to_owned();
    let wide_order = strings(&wide["panes"][grid_a.as_str()]["header_order"]);
    ensure!(wide["panes"][grid_a.as_str()]["header_level"] == 0 && wide_order == ["screenshot", "record", "split-right", "split-down", "duplicate", "zoom", "close"], "a wide {header_kind} header: level {} order {wide_order:?}", wide["panes"][grid_a.as_str()]["header_level"]);
    let (code, _) = call!("POST", "/paneheader?control=zoom&placement=menu");
    ensure!(code == 200, "paneheader zoom menu got {code}");
    let (code, _) = call!("POST", "/paneheader?control=pop&placement=off");
    ensure!(code == 200, "paneheader pop off got {code}");
    let placed = state!();
    let (placed_order, placed_menu) = (strings(&placed["panes"][grid_a.as_str()]["header_order"]), strings(&placed["panes"][grid_a.as_str()]["menu"]));
    ensure!(!placed_order.contains(&"zoom".to_owned()) && placed_menu.contains(&"zoom".to_owned()), "Zoom set to the menu: bar {placed_order:?}, menu {placed_menu:?}");
    ensure!(!placed_order.contains(&"pop".to_owned()) && !placed_menu.contains(&"pop".to_owned()), "Pop out set to Off: bar {placed_order:?}, menu {placed_menu:?}");
    ensure!(placed["header_layout"] == json!({"zoom": "menu", "pop": "off"}), "the layout reads {}", placed["header_layout"]);
    let (code, _) = call!("POST", "/settings?action=open");
    ensure!(code == 200, "settings open got {code}");
    let (code, _) = call!("POST", "/settings?action=tab&tab=general");
    ensure!(code == 200, "settings tab general got {code}");
    draw(window, Some(output.join("client-pane-header-settings.png")), cx)?;
    let (code, _) = call!("POST", "/settings?action=close");
    ensure!(code == 200, "settings close got {code}");
    let (code, _) = call!("POST", "/paneheader?reset=1");
    ensure!(code == 200, "paneheader reset got {code}");
    let reset = until!("Reset put the header back", |s: &Value| strings(&s["panes"][grid_a.as_str()]["header_order"]) == wide_order && s["header_layout"] == json!({}));
    let splits = window.update(cx, |c, _, _| c.splits_to(&grid_a))?;
    ensure!(!splits.is_empty(), "the grid's first pane has no split above it");
    let narrow_ratio = |split: &str, ratio: f64| -> Result<()> {
        let out = std::process::Command::new(&cli)
            .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "pane", "ratio", split, &ratio.to_string()]).output()?;
        ensure!(out.status.success(), "pane ratio {split} {ratio}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok(())
    };
    let mut narrowed = vec![];
    let mut last_width = frame(&wide, &grid_a)[2];
    // Headers about 311, 172 and 96 pt wide: all seven controls, then Zoom and Close, then only Close. The share each
    // side-by-side split above the pane takes comes from the grid's width, which the window and the sidebar set.
    let grid_w = window.update(cx, |c, _, _| {
        let leaves = c.scene().0;
        let x0 = leaves.iter().map(|p| p.rect.x).fold(f32::MAX, f32::min);
        let x1 = leaves.iter().map(|p| p.rect.x + p.rect.w).fold(0f32, f32::max);
        f64::from(x1 - x0)
    })?;
    let across = splits.iter().filter(|s| s.horizontal).count().max(1) as f64;
    for (width, level) in [(311., 0), (172., 3), (96., 4)] {
        let share = (width / grid_w).powf(1. / across).clamp(0.1, 0.9); // wheeld takes ratios from 0.1 to 0.9
        for s in &splits {
            narrow_ratio(&s.id, if s.first { share } else { 1. - share })?;
        }
        let narrow = until!("the narrowed header dropping controls", |s: &Value| (level == 0 || s["panes"][grid_a.as_str()]["header_level"].as_u64().unwrap_or(0) > 0) && frame(s, &grid_a)[2] < last_width - 1.);
        last_width = frame(&narrow, &grid_a)[2];
        let (order, more) = (strings(&narrow["panes"][grid_a.as_str()]["header_order"]), strings(&narrow["panes"][grid_a.as_str()]["more_menu"]));
        for id in &wide_order {
            let dropped = !order.contains(id);
            // Both split buttons are items of the menu's Split submenu.
            let offered = more.contains(id) || (id.starts_with("split-") && more.contains(&"split".to_owned()));
            // A right-click offers it too (`menu`; Split and Close are listed there on their own).
            ensure!(id != "screenshot" || !dropped || strings(&narrow["panes"][grid_a.as_str()]["menu"]).contains(id), "{id} dropped and not in the right-click menu: {}", narrow["panes"][grid_a.as_str()]["menu"]);
            ensure!(!dropped || offered, "{id} dropped from a {} pt header (level {}) and not in its ⋯ menu {more:?}", frame(&narrow, &grid_a)[2], narrow["panes"][grid_a.as_str()]["header_level"]);
        }
        ensure!(order.ends_with(&["close".to_owned()]), "a narrow header kept {order:?}");
        ensure!(narrow["panes"][grid_a.as_str()]["header_level"] == level, "a {} pt header is at level {}, not {level}: {order:?}", frame(&narrow, &grid_a)[2], narrow["panes"][grid_a.as_str()]["header_level"]);
        narrowed.push(json!({"share": share, "width": frame(&narrow, &grid_a)[2], "level": narrow["panes"][grid_a.as_str()]["header_level"], "bar": order, "menu": more}));
    }
    // The pane menu (no ⋯ button in the bar) opens at the header's level.
    let narrow_now = state!();
    window.update(cx, |c, _, _| c.open_pane_menu(&grid_a, 420., 120.))?;
    let dots_open = until!("the pane menu opened", |s: &Value| s["pane_menu"]["pane"] == grid_a.as_str());
    ensure!(dots_open["pane_menu"]["level"] == narrow_now["panes"][grid_a.as_str()]["header_level"], "the ⋯ menu opened at level {} for a header at {}", dots_open["pane_menu"]["level"], narrow_now["panes"][grid_a.as_str()]["header_level"]);
    draw(window, Some(output.join("client-header-narrow-menu.png")), cx)?;
    let (code, _) = call!("POST", "/key?keys=escape");
    ensure!(code == 200 && state!()["pane_menu"].is_null(), "Esc left the ⋯ menu open");
    for s in &splits {
        narrow_ratio(&s.id, s.ratio)?;
    }
    let widened = until!("the widened header drawing every control again", |s: &Value| s["panes"][grid_a.as_str()]["header_level"] == 0 && strings(&s["panes"][grid_a.as_str()]["header_order"]) == wide_order);
    let mut header_report = json!({"kind": header_kind, "wide": wide_order, "placed": {"bar": placed_order, "menu": placed_menu}, "reset": strings(&reset["panes"][grid_a.as_str()]["header_order"]), "narrowed": narrowed,
        "dots_level": dots_open["pane_menu"]["level"], "widened": frame(&widened, &grid_a)});
    // The menu drawn, and Esc closing it.
    let (code, _) = call!("POST", format!("/panemenu?action=open&pane={grid_a}&x=420&y=120"));
    ensure!(code == 200, "panemenu open got {code}");
    let opened = state!();
    ensure!(opened["pane_menu"]["pane"] == grid_a.as_str(), "the pane menu did not open: {}", opened["pane_menu"]);
    draw(window, Some(output.join("client-pane-menu.png")), cx)?;
    let (code, escaped) = call!("POST", "/key?keys=escape");
    ensure!(code == 200 && escaped["taken"] == true && state!()["pane_menu"].is_null(), "Esc left the pane menu open: {escaped}");
    // Pane info (wheel-ynjo.8.4.2): set into the bar (ADR-0060 keeps it in the ⋯ menu by
    // default), the header's ⓘ by a real press opens the popover with the fields `wheel pane info`
    // lists for the pane, and a field's copy puts its value on the clipboard.
    let (code, _) = call!("POST", format!("/paneheader?control=info&placement=bar"));
    ensure!(code == 200, "paneheader info bar got {code}");
    until!("the header drawing Pane info in the bar", |s: &Value| s["panes"][grid_a.as_str()]["header_buttons"]["info"]["frame"].is_array());
    let (ok, cli_info, err) = run_pumped(&["pane", "info", &grid_a, "--json"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane info {grid_a} failed: {err}");
    let cli_fields: Vec<(String, String)> = serde_json::from_str::<Value>(&cli_info)?["fields"].as_array().into_iter().flatten().map(|f| (f["label"].as_str().unwrap_or_default().to_owned(), f["value"].as_str().unwrap_or_default().to_owned())).collect();
    ensure!(!cli_fields.is_empty(), "wheel pane info lists no fields for {grid_a}: {cli_info}");
    let info_button = state!()["panes"][grid_a.as_str()]["header_buttons"]["info"]["frame"].clone();
    ensure!(info_button.is_array(), "the header draws no Pane info button: {}", state!()["panes"][grid_a.as_str()]["header_order"]);
    let at = [info_button[0].as_f64().unwrap_or(0.) + 9., info_button[1].as_f64().unwrap_or(0.) + 9.];
    native.call(json!({"op":"post_mouse","kind":"down","point":at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":at}));
    let info_open = until!("the ⓘ press opening the Pane info popover with its fields", |s: &Value| s["pane_info"]["pane"] == grid_a.as_str() && s["pane_info"]["fields"].is_array());
    let shown_fields: Vec<(String, String)> = info_open["pane_info"]["fields"].as_array().into_iter().flatten().map(|f| (f["label"].as_str().unwrap_or_default().to_owned(), f["value"].as_str().unwrap_or_default().to_owned())).collect();
    ensure!(shown_fields == cli_fields, "the popover lists {shown_fields:?}, wheel pane info {cli_fields:?}");
    draw(window, Some(output.join("client-pane-info.png")), cx)?;
    window.update(cx, |c, _, cx| c.copy_info_reference(cx))?;
    let copied = window.update(cx, |c, _, cx| (cx.read_from_clipboard().and_then(|i| i.text()), c.pane_info_json()["copied"].clone()))?;
    let cli_reference = serde_json::from_str::<Value>(&cli_info)?["reference"].as_str().unwrap_or_default().to_owned();
    ensure!(!cli_reference.is_empty() && cli_reference.starts_with("wheel-pane: "), "wheel pane info gave no pane reference: {cli_info}");
    ensure!(copied.0.as_deref() == Some(cli_reference.as_str()) && copied.1 == true, "the copy button put {:?} on the clipboard ({}), wheel pane info says {cli_reference:?}", copied.0, copied.1);
    let (code, _) = call!("POST", "/key?keys=escape");
    ensure!(code == 200 && state!()["pane_info"].is_null(), "Esc left the Pane info popover open");
    // Reset, it is Pane Info in the ⋯ menu and the bar leaves it out; the menu item opens it.
    let (code, _) = call!("POST", format!("/paneheader?reset=1"));
    ensure!(code == 200, "paneheader reset got {code}");
    let info_in_menu = until!("the reset header leaving Pane info to the ⋯ menu", |s: &Value| strings(&s["panes"][grid_a.as_str()]["header_order"]) == wide_order);
    let info_item = info_in_menu["panes"][grid_a.as_str()]["menu"].as_array().and_then(|m| m.iter().find(|i| i["id"] == "info")).cloned().unwrap_or(Value::Null);
    ensure!(info_item["title"] == "Pane Info" && !strings(&info_in_menu["panes"][grid_a.as_str()]["header_order"]).contains(&"info".to_owned()), "Pane info set to the ⋯ menu: item {info_item}, bar {:?}", info_in_menu["panes"][grid_a.as_str()]["header_order"]);
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_a}&item=info"));
    ensure!(code == 200, "the ⋯ menu's Pane Info got {code}");
    until!("the menu item opening the Pane info popover", |s: &Value| s["pane_info"]["pane"] == grid_a.as_str() && s["pane_info"]["fields"].is_array());
    let (code, _) = call!("POST", "/key?keys=escape");
    ensure!(code == 200 && state!()["pane_info"].is_null(), "Esc left the Pane info popover open");
    header_report["info"] = json!({"fields": cli_fields.len(), "copied": copied.1.clone(), "menu_item": info_item["title"]});
    // Copy pane image (wheel-ynjo.8.4.3): the header's camera by a real press puts a PNG of the
    // pane on the clipboard and posts "Copied <pane> as an image", which goes 3 s later; it is in
    // the bar by default, and set to the ⋯ menu it is Copy Pane Image there and copies the same way.
    let png_on_clipboard = |cx: &mut AsyncApp| -> Result<Option<(u32, u32)>> {
        let image = window.update(cx, |_, _, cx| cx.read_from_clipboard().and_then(|item| item.entries().iter().find_map(|e| match e { gpui::ClipboardEntry::Image(i) => Some(i.clone()), _ => None })))?;
        Ok(image.filter(|i| i.format == gpui::ImageFormat::Png && i.bytes.starts_with(&[0x89, b'P', b'N', b'G'])).and_then(|i| image::load_from_memory(&i.bytes).ok().map(|d| (d.width(), d.height()))))
    };
    window.update(cx, |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("nothing copied yet".into())))?;
    let notice = format!("Copied {grid_a} as an image");
    let has_notice = |s: &Value| s["toasts"].as_array().is_some_and(|t| t.iter().any(|x| x["id"] == "pane-image" && x["text"] == notice.as_str() && x["level"] == "notice"));
    let camera = until!("the header drawing Copy pane image in the bar", |s: &Value| s["panes"][grid_a.as_str()]["header_buttons"]["screenshot"]["frame"].is_array())["panes"][grid_a.as_str()]["header_buttons"]["screenshot"]["frame"].clone();
    ensure!(camera.is_array(), "the header draws no Copy pane image button: {}", state!()["panes"][grid_a.as_str()]["header_order"]);
    let at = [camera[0].as_f64().unwrap_or(0.) + 9., camera[1].as_f64().unwrap_or(0.) + 9.];
    native.call(json!({"op":"post_mouse","kind":"down","point":at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":at}));
    until!("the camera press posting the copied notice", |s: &Value| has_notice(s));
    let posted = std::time::Instant::now();
    let pane_png = png_on_clipboard(cx)?.ok_or_else(|| anyhow::anyhow!("the clipboard holds no PNG after Copy pane image"))?;
    ensure!(pane_png.0 > 0 && pane_png.1 > 0, "the copied pane image is {pane_png:?}");
    until!("the copied notice clearing after 3 s", |s: &Value| !has_notice(s));
    let notice_ms = posted.elapsed().as_millis();
    ensure!((1500..=5500).contains(&notice_ms), "the copied notice stayed {notice_ms} ms after it was seen, wanted about 3000");
    window.update(cx, |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("nothing copied yet".into())))?;
    let (code, _) = call!("POST", format!("/paneheader?control=screenshot&placement=menu"));
    ensure!(code == 200, "paneheader screenshot menu got {code}");
    let shot_in_menu = until!("Copy pane image moved to the ⋯ menu", |s: &Value| !strings(&s["panes"][grid_a.as_str()]["header_order"]).contains(&"screenshot".to_owned()));
    let shot_item = shot_in_menu["panes"][grid_a.as_str()]["menu"].as_array().and_then(|m| m.iter().find(|i| i["id"] == "screenshot")).cloned().unwrap_or(Value::Null);
    ensure!(shot_item["title"] == "Copy Pane Image" && !strings(&shot_in_menu["panes"][grid_a.as_str()]["header_order"]).contains(&"screenshot".to_owned()), "Copy pane image set to the ⋯ menu: item {shot_item}, bar {:?}", shot_in_menu["panes"][grid_a.as_str()]["header_order"]);
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_a}&item=screenshot"));
    ensure!(code == 200, "the ⋯ menu's Copy Pane Image got {code}");
    until!("the menu item posting the copied notice", |s: &Value| has_notice(s));
    ensure!(png_on_clipboard(cx)?.is_some(), "the clipboard holds no PNG after the menu's Copy Pane Image");
    until!("the copied notice gone", |s: &Value| !has_notice(s));
    let (code, _) = call!("POST", format!("/paneheader?reset=1"));
    ensure!(code == 200, "paneheader reset got {code}");
    until!("the reset header drawing Copy pane image again", |s: &Value| strings(&s["panes"][grid_a.as_str()]["header_order"]) == wide_order);
    header_report["screenshot"] = json!({"png": [pane_png.0, pane_png.1], "notice_ms": notice_ms, "menu_item": shot_item["title"]});
    // The chat / terminal switch (wheel-ynjo.8.4.5). A shell with no agent has no other view: its
    // header and menu carry no switch and the command is disabled.
    let (focused_ok, disabled) = window.update(cx, |c, _, _| { c.show_requested(&grid, Some(&grid_a)); (c.focus.current.as_deref() == Some(grid_a.as_str()), !c.action_enabled("switch-view")) })?;
    ensure!(focused_ok && disabled, "switch-view should be disabled on the shell {grid_a}");
    ensure!(!strings(&state!()["panes"][grid_a.as_str()]["menu"]).contains(&"switch-view".to_owned()), "a shell's menu offers the switch");
    // A Claude Code agent pane with a conversation: the floating button shows it as a terminal on
    // the same conversation, wheeld reporting the pane as a terminal running the agent.
    let (ok, _, err) = run_pumped(&["pane", "start", &grid_b, "agent", "--agent", "claude"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel pane start {grid_b} agent failed: {err}");
    until!("the second pane an agent pane", |s: &Value| s["panes"][grid_b.as_str()]["kind"] == "agent" && s["panes"][grid_b.as_str()]["harness"] == "claude");
    let (ok, _, err) = run_pumped(&["agent", "send", &grid_b, "a message to resume", "--timeout", "30"], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel agent send {grid_b} failed: {err}");
    // The switch is always an item of the pane menu, and a floating button over the body while
    // Settings shows it: `title` names the item either way.
    let offers_switch = |s: &Value, title: &str| -> bool {
        s["panes"][grid_b.as_str()]["menu"].as_array().is_some_and(|m| m.iter().any(|i| i["id"] == "switch-view" && i["title"] == title && i["enabled"] == true))
    };
    until!("the agent pane offering Show in Terminal", |s: &Value| offers_switch(s, "Show in Terminal"));
    let agent_offer = "Show in Terminal";
    // The floating button by a real press; it draws a frame later than the menu item.
    let mut float = None;
    for _ in 0..50 {
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
        draw(window, None, cx)?;
        float = window.update(cx, |c, _, _| c.control_bounds(&grid_b, "view-float"))?;
        if float.is_some() {
            break;
        }
    }
    let float = float.ok_or_else(|| anyhow::anyhow!("the agent pane {grid_b} drew no floating switch button"))?;
    ensure!(float.2 <= 32. && float.3 <= 32., "the floating switch button is {float:?}, an icon with no text");
    let at = [f64::from(float.0) + f64::from(float.2) / 2., f64::from(float.1) + f64::from(float.3) / 2.];
    native.call(json!({"op":"post_mouse","kind":"down","point":at}));
    native.call(json!({"op":"post_mouse","kind":"up","point":at}));
    let switch_from = "floating button";
    let as_terminal = until!("the floating button showing the agent pane as a terminal", |s: &Value| s["panes"][grid_b.as_str()]["kind"] == "terminal" && s["panes"][grid_b.as_str()]["harness"] == "claude");
    ensure!(offers_switch(&as_terminal, "Show as Chat"), "the terminal offers no Show as Chat: {}", as_terminal["panes"][grid_b.as_str()]);
    let terminal_offer = "Show as Chat";
    // Settings can hide the floating button; the menu item still shows the chat again.
    window.update(cx, |_, _, _| wheel_gpui::saved::set_shows_view_button(false))?;
    draw(window, None, cx)?;
    ensure!(window.update(cx, |c, _, _| c.control_bounds(&grid_b, "view-float"))?.is_none(), "the floating button stayed with Show chat / terminal button off");
    ensure!(offers_switch(&state!(), "Show as Chat"), "the menu lost the switch with the button off");
    until_stand_in_ready(&grid_b, &mut connection, &mut layouts, window, cx).await?;
    let (code, _) = call!("POST", format!("/panemenu?action=open&pane={grid_b}&x=420&y=120"));
    ensure!(code == 200, "panemenu open got {code}");
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_b}&item=switch-view"));
    ensure!(code == 200, "the ⋯ menu's Show as Chat got {code}");
    until!("the ⋯ menu item showing the terminal as a chat", |s: &Value| s["panes"][grid_b.as_str()]["kind"] == "agent");
    window.update(cx, |_, _, _| wheel_gpui::saved::set_shows_view_button(true))?;
    // shift+cmd+t on the focused pane: to the terminal and back.
    for (what, kind) in [("the terminal", "terminal"), ("the chat", "agent")] {
        if kind == "agent" {
            until_stand_in_ready(&grid_b, &mut connection, &mut layouts, window, cx).await?;
        }
        window.update(cx, |c, _, _| c.show_requested(&grid, Some(&grid_b)))?;
        let (code, pressed) = call!("POST", "/key?keys=shift%2Bcmd%2Bt");
        ensure!(code == 200 && pressed["taken"] == true, "shift+cmd+t was not taken: {pressed}");
        until!(format!("shift+cmd+t showing {what}"), |s: &Value| s["panes"][grid_b.as_str()]["kind"] == kind);
    }
    // Copy pane image of an agent pane, which the window draws itself: the PNG is the pane's
    // rectangle of the window's frame, its size the rectangle's times the backing scale.
    window.update(cx, |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("nothing copied yet".into())))?;
    let agent_notice = format!("Copied {grid_b} as an image");
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_b}&item=screenshot"));
    ensure!(code == 200, "Copy pane image on the agent pane got {code}");
    let copied_agent = until!("Copy pane image posting its notice for the agent pane", |s: &Value| s["toasts"].as_array().is_some_and(|t| t.iter().any(|x| x["id"] == "pane-image" && x["text"] == agent_notice.as_str() && x["level"] == "notice")));
    let agent_png = png_on_clipboard(cx)?.ok_or_else(|| anyhow::anyhow!("the clipboard holds no PNG after copying the agent pane: {}", copied_agent["toasts"]))?;
    let agent_frame = frame(&copied_agent, &grid_b);
    let backing = window.update(cx, |_, w, _| w.scale_factor())? as f64;
    ensure!((f64::from(agent_png.0) - agent_frame[2] * backing).abs() <= 1.5 && (f64::from(agent_png.1) - agent_frame[3] * backing).abs() <= 1.5, "the agent pane image is {agent_png:?} px, its rectangle {agent_frame:?} pt at scale {backing}");
    header_report["agent_image"] = json!({"png": [agent_png.0, agent_png.1], "frame": agent_frame, "scale": backing});
    header_report["switch"] = json!({"from": switch_from, "shell_disabled": disabled, "agent_offer": agent_offer, "terminal_offer": terminal_offer});
    // Move to Space… opens the palette in move mode, without the pane's own space; its first row,
    // New Space, sends the second pane to a space of its own.
    let spaces_before = state!()["spaces"].as_array().map(Vec::len).unwrap_or(0);
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={grid_b}&item=move"));
    ensure!(code == 200, "Move to Space… got {code}");
    let moving = until!("the palette in move mode", |s: &Value| s["palette"]["mode"] == "move_pane" && s["palette"]["moving"] == grid_b.as_str());
    ensure!(strings(&moving["palette"]["rows"]).first().map(String::as_str) == Some("move:new-space") && !strings(&moving["palette"]["rows"]).contains(&format!("move:{grid}")), "move mode lists {}", moving["palette"]["rows"]);
    let (code, _) = call!("POST", "/palette?action=run");
    ensure!(code == 200, "New Space in the palette got {code}");
    let moved_out = until!("the second pane in a new space", |s: &Value| s["spaces"].as_array().is_some_and(|a| a.len() == spaces_before + 1) && !grid_panes(s).contains(&grid_b));
    let new_space = moved_out["panes"][grid_b.as_str()]["space"].as_str().unwrap_or_default().to_owned();
    ensure!(!new_space.is_empty() && new_space != grid, "the second pane is in {new_space:?}");
    // Back to the fixture space by a focus request, and the two spaces made here go.
    let (ok, _, err) = run_pumped(&["space", "focus", &fixture_space], &mut connection, &mut layouts, window, cx).await?;
    ensure!(ok, "wheel space focus back failed: {err}");
    until!("the fixture space showing again", |s: &Value| s["active"] == fixture_space.as_str());
    for space in [&new_space, &grid] {
        let (ok, _, err) = run_pumped(&["space", "close", space], &mut connection, &mut layouts, window, cx).await?;
        ensure!(ok, "wheel space close {space} failed: {err}");
    }
    // Browser controls, on the fixture's browser pane in the space shown again: the pane menu has
    // no browser items (the row's ⋯ holds them), and a palette action still presses the browser.
    let shown = state!();
    let browser_pane = shown["panes"].as_object().and_then(|p| p.iter().find(|(_, v)| v["kind"] == "browser" && v["space"] == fixture_space.as_str()).map(|(k, _)| k.clone())).ok_or_else(|| anyhow::anyhow!("no browser pane in {fixture_space}"))?;
    ensure!(!strings(&shown["panes"][browser_pane.as_str()]["menu"]).iter().any(|id| id.starts_with("browser:")) && !strings(&shown["panes"][browser_pane.as_str()]["header_order"]).contains(&"browser".to_owned()), "the browser pane's header offers browser controls: {}", shown["panes"][browser_pane.as_str()]);
    let presses_before = state!()["presses"].clone();
    window.update(cx, |c, _, _| c.run_header_menu("browser:reload", &browser_pane))?;
    until!("Reload pressing the browser's reload", |s: &Value| s["presses"] != presses_before && s["presses"].as_array().and_then(|p| p.last()).and_then(Value::as_str).is_some_and(|x| x == format!("browser {browser_pane} Reload") || x == format!("browser {browser_pane} Stop")));
    header_report["browser"] = json!({"pane": browser_pane});
    // The pane menu turns the pane's own pushes off and on (`pane_push`), its title read back
    // from the leaf's `quiet` in wheeld's layout, on the fixture's
    // browser pane: the grid space is closed by now.
    let push_title = |s: &Value| -> String {
        s["panes"][browser_pane.as_str()]["menu"].as_array().and_then(|m| m.iter().find(|i| i["id"] == "push")).and_then(|i| i["title"].as_str()).unwrap_or_default().to_owned()
    };
    let push_before = push_title(&state!());
    ensure!(push_before == "Mute Notifications", "a pane that sends pushes offers {push_before:?}");
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={browser_pane}&item=push"));
    ensure!(code == 200, "Mute Notifications got {code}");
    until!("Mute Notifications making the pane quiet", |s: &Value| push_title(s) == "Unmute Notifications");
    let (code, _) = call!("POST", format!("/panemenu?action=open&pane={browser_pane}&x=420&y=120"));
    ensure!(code == 200, "the quiet pane's menu did not open: {code}");
    draw(window, Some(output.join("client-pane-menu-quiet.png")), cx)?;
    let (code, _) = call!("POST", "/panemenu?action=close");
    ensure!(code == 200, "the quiet pane's menu did not close: {code}");
    let listed = std::process::Command::new(&cli).args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "status", "--json"]).output()?;
    ensure!(String::from_utf8_lossy(&listed.stdout).replace(char::is_whitespace, "").contains("\"quiet\":true"), "wheeld's status shows no quiet pane after Mute Notifications");
    let (code, _) = call!("POST", format!("/panemenu?action=run&pane={browser_pane}&item=push"));
    ensure!(code == 200, "Unmute Notifications got {code}");
    until!("Unmute Notifications letting the pane push again", |s: &Value| push_title(s) == "Mute Notifications");
    header_report["push"] = json!({"before": push_before, "toggled": true});
    pump(&mut connection, 500, &mut layouts, window, cx).await?;
    Ok((Run { connection, layouts, window, native, markers, output }, debug, header_report, new_space))
}

/// A wheeld that lacks an op this client knows connects and works, with Restart Server offered;
/// one at another compatibility level shows which side is behind instead of the window.
async fn older_server(run: Run, native_panes: Vec<(String, String)>, cx: &mut AsyncApp) -> Result<(Run, Value, Vec<(String, String)>, usize, PathBuf, PathBuf)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    let upstream = format!("{}?token={}", default_url(), std::fs::read_to_string(default_token_file())?.trim());
    // A merely older wheeld (ADR-0050): the fixture daemon behind a proxy that drops `pane_reload`
    // from its `ops` and lowers its protocol. The window over it comes up with the layout, and the
    // restart is a notice beside it, never in its place.
    let lacking = OlderProxy::start(&upstream, |status| {
        status["protocol"] = json!(status["protocol"].as_u64().unwrap_or(1) - 1);
        if let Some(ops) = status["ops"].as_array_mut() {
            ops.retain(|op| op != "pane_reload");
        }
    })?;
    let lacking_endpoint = Endpoint::new(&lacking.url, &default_token_file())?;
    let mut lacking_connection = Connection::open(lacking_endpoint.clone());
    let lacking_window = cx.update(|app| wheel_gpui::create_window(app, lacking_connection.send.clone(), lacking_endpoint, None, None, true, wheel_gpui::Opening::Main, None))?;
    let mut lacking_layouts = 0usize;
    for _ in 0..100 {
        pump(&mut lacking_connection, 100, &mut lacking_layouts, lacking_window, cx).await?;
        if lacking_layouts > 0 && lacking_window.update(cx, |c, _, _| c.server_offer.is_some())? {
            break;
        }
    }
    draw(lacking_window, Some(output.join("client-server-lacks-op.png")), cx)?;
    let (lacking_link, lacking_toasts, lacking_state, can_reload) = lacking_window.update(cx, |c, _, _| (c.link.clone(), c.toasts(), c.state_json(), c.server_has("pane_reload")))?;
    ensure!(lacking_link == Link::Up && lacking_layouts > 0, "the window over a wheeld lacking one op read {lacking_link:?} with {lacking_layouts} layouts");
    ensure!(!can_reload, "the window believes the lacking wheeld has pane_reload");
    ensure!(lacking_state["server_offer"]["lacks"] == json!(["pane_reload"]), "the lacking window's offer reads {}", lacking_state["server_offer"]);
    ensure!(lacking_state["spaces"].as_array().is_some_and(|s| !s.is_empty()), "the lacking window shows no spaces");
    ensure!(lacking_toasts.iter().any(|t| t.id == "server-update"), "no Restart Server notice over a wheeld lacking an op: {lacking_toasts:?}");
    lacking_window.update(cx, |_, w, _| w.remove_window())?;
    drop(lacking_connection);
    let lacking_rewritten = lacking.stop();
    ensure!(lacking_rewritten >= 1, "the proxy rewrote no status reply: the window never met the lacking wheeld");
    // A wheeld at a lower compatibility level (wheel-ynjo.2): the same proxy lowers `compat`. The
    // window over it never comes up: it says what is incompatible and offers Restart Server, whose
    // click runs `WHEEL_SERVER_STOP` then `WHEEL_SERVER_START`.
    let proxy = OlderProxy::start(&upstream, |status| status["compat"] = json!(wheel_proto::COMPAT - 1))?;
    let older = Endpoint::new(&proxy.url, &default_token_file())?;
    let mut older_connection = Connection::open(older.clone());
    let older_window = cx.update(|app| wheel_gpui::create_window(app, older_connection.send.clone(), older, None, None, true, wheel_gpui::Opening::Main, None))?;
    let mut older_layouts = 0usize;
    let mut older_link = Link::Connecting;
    for _ in 0..100 {
        pump(&mut older_connection, 100, &mut older_layouts, older_window, cx).await?;
        older_link = older_window.update(cx, |c, _, _| c.link.clone())?;
        if matches!(older_link, Link::Incompatible { .. }) {
            break;
        }
    }
    ensure!(older_link == (Link::Incompatible { server: wheel_proto::COMPAT - 1, client: wheel_proto::COMPAT }), "the window over the older wheeld read {older_link:?}");
    ensure!(older_layouts == 0, "a layout came through from the older wheeld");
    draw(older_window, None, cx)?;
    let (older_banner, older_toasts, older_state) = older_window.update(cx, |c, _, _| (c.link.banner(), c.toasts(), c.state_json()))?;
    ensure!(older_banner == "This Wheel needs a newer wheeld", "the banner over the older wheeld reads {older_banner:?}");
    let server_toast = older_toasts.iter().find(|t| t.id == "server-update").cloned().ok_or_else(|| anyhow::anyhow!("no server-update notice over the older wheeld: {older_toasts:?}"))?;
    let server_toast_actions: Vec<&str> = server_toast.actions.iter().map(|a| a.title.as_ref()).collect();
    ensure!(server_toast.text == "The server was updated." && server_toast_actions == ["Restart Server"], "the server notice reads {server_toast:?}");
    let older_view = json!({"server_offer": older_state["server_offer"], "connection": older_state["connection"], "spaces": older_state["spaces"]});
    ensure!(older_view == json!({"server_offer": null, "connection": "incompatible", "spaces": []}), "the older window's state reads {older_view}");
    // The other machines stay reachable: the sidebar draws beside the notice.
    older_window.update(cx, |c, _, _| c.set_sidebar(true))?;
    draw(older_window, Some(output.join("client-server-updated.png")), cx)?;
    let older_hosts = older_window.update(cx, |c, _, _| c.state_json()["sidebar"]["hosts"].clone())?;
    ensure!(older_hosts.as_array().is_some_and(|h| !h.is_empty()), "no machine in the sidebar beside an older wheeld: {older_hosts}");
    let (stop_file, start_file) = (output.join("server.stop"), output.join("server.start"));
    older_window.update(cx, |c, _, cx| c.run_toast_action(&server_toast.actions[0].act, cx))?;
    let mut restart_log = None;
    for _ in 0..50 {
        pump(&mut older_connection, 100, &mut older_layouts, older_window, cx).await?;
        draw(older_window, None, cx)?;
        restart_log = wheel_gpui::view::server::with(|s| s.log.iter().rev().find(|l| l.starts_with("server: restart")).cloned()).flatten();
        if restart_log.as_deref() == Some("server: restarted from the app") {
            break;
        }
    }
    ensure!(restart_log.as_deref() == Some("server: restarted from the app"), "Restart Server ended with {restart_log:?}");
    ensure!(stop_file.exists() && start_file.exists(), "Restart Server did not run both commands: stop {} start {}", stop_file.exists(), start_file.exists());
    older_window.update(cx, |c, _, _| c.dismiss_toast(&server_toast))?;
    let (after_dismiss, older_log): (Vec<String>, Vec<String>) = older_window.update(cx, |c, _, _| (c.toasts().iter().map(|t| t.id.clone()).collect(), c.toast_log.iter().chain(wheel_gpui::view::server::with(|s| s.log.clone()).unwrap_or_default().iter()).filter(|l| l.starts_with("server")).cloned().collect()))?;
    ensure!(!after_dismiss.iter().any(|id| id == "server-update"), "the server notice stayed after its close: {after_dismiss:?}");
    older_window.update(cx, |_, w, _| w.remove_window())?;
    drop(older_connection);
    let proxy_port = proxy.port;
    let proxy_frames = proxy.stop();
    ensure!(proxy_frames >= 1, "the proxy rewrote no status reply: the older window never met the lowered protocol");
    // The first window, on the fixture wheeld itself, has nothing to offer.
    let (main_state, main_toasts) = window.update(cx, |c, _, _| (c.state_json(), c.toasts()))?;
    ensure!(main_state["server_offer"]["compat"] == json!(wheel_proto::COMPAT) && main_state["server_offer"]["lacks"] == json!([]), "the fixture wheeld's offer reads {}", main_state["server_offer"]);
    ensure!(!main_toasts.iter().any(|t| t.id == "server-update"), "a server notice over the fixture wheeld: {main_toasts:?}");
    let server_updated_report = json!({"lacking": {"connection": lacking_state["connection"], "server_offer": lacking_state["server_offer"], "layouts": lacking_layouts, "frames_rewritten": lacking_rewritten},
        "proxy_port": proxy_port, "proxy_frames_rewritten": proxy_frames, "connection": older_state["connection"],
        "banner": older_banner, "toast": {"text": server_toast.text, "actions": server_toast_actions}, "restart_log": restart_log, "stop_ran": stop_file.exists(), "start_ran": start_file.exists(),
        "after_dismiss": after_dismiss, "log": older_log, "main_server_offer": main_state["server_offer"]});
    let (request, done) = (output.join("restart.request"), output.join("restart.done"));
    let _ = std::fs::remove_file(&done);
    let status_before_restart = native.status();
    let identities_before: Vec<(String, String)> = native_panes.iter().map(|(id, _)| (id.clone(), identity(&status_before_restart, id))).collect();
    let layouts_before_restart = layouts;
    Ok((Run { connection, layouts, window, native, markers, output }, server_updated_report, identities_before, layouts_before_restart, done, request))
}

/// The server lifecycle control, and a wheeld restart every native view survives.
async fn server_lifecycle_and_restart(run: Run, native_panes: Vec<(String, String)>, terms: Vec<&String>, webs: Vec<&String>, done: PathBuf, request: PathBuf, identities_before: Vec<(String, String)>, layouts_before_restart: usize, cx: &mut AsyncApp) -> Result<(Run, Value, bool, String, String, Value, Vec<(String, String)>, String, Value)> {
    #[allow(unused_variables, unused_mut)]
    let Run { mut connection, mut layouts, window, native, markers, output } = run;
    // The server lifecycle (wheel-ynjo.3): the fixture wheeld is one this app did not install, so
    // the control is the commands kind, the word over it reads Running, and no source line is
    // logged (there is no bundled source to compare). A terminated wheeld sends `stopping` first:
    // the client expects it back for 10 s, with no "unreachable" notice meanwhile, and says so when
    // it answers again.
    // The window's own lines and the app's server control's: one control serves every window.
    let log_lines = |c: &Client, prefix: &str| -> Vec<String> {
        c.toast_log.iter().chain(wheel_gpui::view::server::with(|s| s.log.clone()).unwrap_or_default().iter()).filter(|l| l.starts_with(prefix)).cloned().collect()
    };
    let restart_expected = || wheel_gpui::view::server::with(|s| s.watch.restart_expected).unwrap_or(false);
    let control_kind = wheel_gpui::view::server::with(|s| s.control.kind().to_owned()).unwrap_or_default();
    // The older window's Restart Server stopped nothing, so this Mac's wheeld reads Restarting…
    // until the restart's deadline clears it.
    for _ in 0..600 {
        if window.update(cx, |c, _, _| c.server_status_word().word == "Running")? {
            break;
        }
        pump(&mut connection, 100, &mut layouts, window, cx).await?;
    }
    let (word_before, control_log): (String, Vec<String>) = window.update(cx, |c, _, _| (c.server_status_word().word, log_lines(c, "daemon ")))?;
    ensure!(control_kind == "commands" && word_before == "Running", "over the fixture wheeld the control is {control_kind} and the word {word_before}");
    ensure!(control_log.is_empty(), "a bundled-server line over the fixture wheeld: {control_log:?}");
    std::fs::write(&request, "1.5")?;
    let (mut saw_down, mut down_reason, mut up_again) = (false, String::new(), false);
    let mut banner_while_down = String::new();
    let (mut expected_while_down, mut unreachable_while_expected, mut word_while_down) = (false, false, String::new());
    for _ in 0..400 {
        pump(&mut connection, 50, &mut layouts, window, cx).await?;
        let (link, banner, expected, unreachable, word) = window.update(cx, |c, _, cx| {
            c.tick_server(cx);
            (c.link.clone(), c.link.banner(), restart_expected(), c.toasts().iter().any(|t| t.id == "unreachable"), c.server_status_word().word)
        })?;
        if let Link::Down(reason) = &link {
            saw_down = true;
            down_reason = reason.clone();
            banner_while_down = banner;
            expected_while_down |= expected;
            unreachable_while_expected |= expected && unreachable;
            word_while_down = word;
        }
        if saw_down && link == Link::Up && done.exists() {
            up_again = true;
            break;
        }
    }
    ensure!(saw_down, "the client never reported wheeld down");
    ensure!(up_again, "the client did not come back up after the restart (layouts {layouts})");
    let (expected_after, server_log): (bool, Vec<String>) = window.update(cx, |c, _, _| (restart_expected(), log_lines(c, "server: wheeld")))?;
    ensure!(expected_while_down, "wheeld's `stopping` did not put the client in its restart window: {server_log:?}");
    ensure!(!unreachable_while_expected, "an unreachable notice showed while a restart was expected");
    ensure!(word_while_down == "Restarting…", "the word while wheeld restarts reads {word_while_down}");
    ensure!(server_log.iter().any(|l| l == "server: wheeld is stopping; waiting 10 s for it to answer again") && server_log.iter().any(|l| l == "server: wheeld answers again"), "the restart window's log reads {server_log:?}");
    ensure!(!expected_after, "a restart is still expected after wheeld answered again");
    let server_lifecycle_report = json!({"control": control_kind, "word_before": word_before, "word_while_down": word_while_down, "expected_while_down": expected_while_down,
        "unreachable_while_expected": unreachable_while_expected, "expected_after": expected_after, "log": server_log});
    draw(window, None, cx)?;
    pump(&mut connection, 800, &mut layouts, window, cx).await?;
    draw(window, None, cx)?;
    ensure!(layouts > layouts_before_restart, "no layout after the restart");
    wait(&native, "native views on the restarted daemon", |s| webs.iter().all(|w| web_ready(s, w)), cx).await?;
    until_state(&mut connection, &mut layouts, window, "terminals attached on the restarted daemon", |s| terms.iter().all(|t| s["panes"][t.as_str()]["terminal"]["attached"] == true), cx).await?;
    // A new PTY answers text typed into the terminal: only the shell's output holds 42. The pane
    // may be narrow enough to wrap it, so the match ignores line breaks.
    route(window, "/term/type", &[("pane", terms[0].as_str()), ("text", "echo RECONNECTED-$((6*7))\r")], "", cx).await?;
    let typed_after = match until_state(&mut connection, &mut layouts, window, "a restarted terminal answering", |s| viewport(s, terms[0]).replace('\n', "").contains("RECONNECTED-42"), cx).await {
        Ok(s) => s,
        Err(error) => {
            let term = window.update(cx, |c, _, _| c.scene().0.into_iter().find(|p| &p.leaf.id == terms[0]).and_then(|p| p.leaf.term))?;
            let cli = std::env::var("WHEEL_CLIENT_CLI")?;
            let read = std::process::Command::new(&cli)
                .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy(), "term", "read", term.as_deref().unwrap_or("?")])
                .output()?;
            anyhow::bail!("{error:#}\ndaemon term {term:?} reads: {}{}", String::from_utf8_lossy(&read.stdout), String::from_utf8_lossy(&read.stderr));
        }
    };
    draw(window, Some(output.join("client-reconnected.png")), cx)?;
    let status_after = native.status();
    let identities_after: Vec<(String, String)> = native_panes.iter().map(|(id, _)| (id.clone(), identity(&status_after, id))).collect();
    ensure!(identities_before == identities_after, "a page that nothing changed for opened again after the restart: {identities_before:?} {identities_after:?}");
    let banner_after = window.update(cx, |c, _, _| c.link.banner())?;
    ensure!(banner_after.is_empty(), "banner still shown after reconnect: {banner_after}");
    let final_status = native.status();
    ensure!(final_status["visible"] == false && final_status["key_window"] == false && final_status["app_active"] == false, "check took screen/focus");
    Ok((Run { connection, layouts, window, native, markers, output }, server_lifecycle_report, saw_down, down_reason, banner_while_down, typed_after, identities_after, banner_after, final_status))
}

/// The app's one menu bar item, started the first time a step needs it, as the app starts it at launch.
fn app_menu_bar(cx: &mut AsyncApp) -> Result<gpui::Entity<wheel_gpui::view::MenuBar>> {
    if let Some(menu) = cx.update(|_| wheel_gpui::view::menu_bar()) {
        return Ok(menu);
    }
    let endpoint = Endpoint::new(&default_url(), &default_token_file())?;
    Ok(cx.update(|cx| wheel_gpui::view::start_menu_bar(cx, endpoint, true)))
}

/// The menu bar item (wheel-ynjo.7.4.1): its own connection lists every session's spaces, it
/// counts a fixture permission where it waits, its popover draws the cards, New Window opens a
/// window, and closing every window leaves the app running with the item.
#[allow(clippy::type_complexity)]
async fn restore_check(file: &std::path::Path, frames: (&[f32], &[f32]), sessions: (&Option<String>, &String), handles: (ClientWindow, ClientWindow), little_space: Option<&str>, cx: &mut AsyncApp) -> Result<Value> {
    use wheel_gpui::saved::Saved;
    let file = file.to_path_buf();
    // A little window on window 1's space, saved and restored with the two main windows.
    let little_space = little_space.ok_or_else(|| anyhow::anyhow!("window 1 shows no space"))?.to_owned();
    let little_id = cx.update(|app| handles.0.update(app, |c, _, cx| c.open_little(&little_space, cx)))?.ok_or_else(|| anyhow::anyhow!("no little window opened on {little_space}"))?;
    let little = wheel_gpui::window_handle(&little_id).ok_or_else(|| anyhow::anyhow!("no handle for little window {little_id}"))?;
    let near = |a: &[f32], b: &[f32]| a.len() == 4 && b.len() == 4 && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1.);
    // Window 2's zoomed pane is saved and restored with it, and a saved mode this client lacks (`agents`) comes back as Spaces.
    let zoom_pane = handles.1.update(cx, |c, _, _| {
        let (spaces, shown) = (c.layout_lists().1, c.state_json()["active"].clone());
        spaces.iter().find(|s| shown == json!(s.id)).and_then(|s| wheel_gpui::layout::leaves_of(&s.root).first().map(|l| l.id.clone()))
    })?.ok_or_else(|| anyhow::anyhow!("window 2 shows no pane to zoom"))?;
    handles.1.update(cx, |c, _, cx| { c.toggle_zoom(&zoom_pane); cx.notify() })?;
    handles.0.update(cx, |c, _, cx| { c.set_mode("agents"); cx.notify() })?;
    draw(handles.0, None, cx)?;
    draw(handles.1, None, cx)?;
    // The file holds each window's bounds on its display; the reopened windows are measured on screen.
    let bounds_of = |handle: ClientWindow, cx: &mut AsyncApp| -> Result<Vec<f32>> {
        Ok(handle.update(cx, |_, w, _| { let b = w.bounds(); [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from).to_vec() })?)
    };
    tick(cx, 500).await;
    let on_display = (bounds_of(handles.0, cx)?, bounds_of(handles.1, cx)?);
    let little_native = little.update(cx, |c, _, _| c.native())?;
    // The little window's strip is its title bar: AppKit leaves it to the app, and its empty part moves the window.
    let (little_bar, little_w) = little.update(cx, |c, w, _| (c.state_json()["title"]["bar"].clone(), f64::from(f32::from(w.viewport_size().width))))?;
    ensure!(little_bar["left_to_app"] == true, "AppKit keeps the little window's title bar: {little_bar}");
    let strip_gap = [little_w * 0.6, 12.];
    little_native.call(json!({"op":"post_mouse","kind":"down","point":strip_gap}));
    little_native.call(json!({"op":"post_mouse","kind":"up","point":strip_gap}));
    tick(cx, 50).await;
    let little_presses = little.update(cx, |c, _, _| c.state_json()["presses"].clone())?;
    ensure!(little_presses.as_array().is_some_and(|p| p.iter().any(|p| p == "window drag from little strip")), "a press on the little window's strip did not move it: {little_presses}");
    let little_frame: Vec<f32> = wheel_gpui::appkit::window::frame(little_native.ns_view()).map(|p| p.frame.iter().map(|v| *v as f32).collect()).unwrap_or_default();
    let names = |s: &Saved, session: Option<&str>, bounds: &[f32]| s.windows.iter().any(|w| w.session.as_deref() == session && w.place.as_ref().is_some_and(|p| near(&p.frame, bounds)));
    let mut saved = Saved::load(Some(&file));
    for _ in 0..40 {
        if saved.windows.len() == 2 && names(&saved, sessions.0.as_deref(), &on_display.0) && names(&saved, Some(sessions.1), &on_display.1) && saved.littles.iter().any(|l| l.space == little_space && l.place.is_some()) {
            break;
        }
        tick(cx, 100).await;
        saved = Saved::load(Some(&file));
    }
    ensure!(saved.restore && saved.windows.len() == 2 && names(&saved, sessions.0.as_deref(), &on_display.0) && names(&saved, Some(sessions.1), &on_display.1),
        "the saved windows do not name both windows at {on_display:?} on {sessions:?}: {saved:?}");
    let little_saved = saved.littles.iter().find(|l| l.space == little_space).cloned().ok_or_else(|| anyhow::anyhow!("the saved windows hold no little window on {little_space}: {saved:?}"))?;
    ensure!(little_saved.place.is_some() && little_frame.len() == 4, "the little window was saved with no place: {little_saved:?}, on screen at {little_frame:?}");
    let (endpoint, hidden) = handles.0.update(cx, |c, _, _| c.opener())?;
    // Every handle `open_saved` returned, measured until each shows its session at its frame.
    async fn settle(opened: &[ClientWindow], want: &[(Option<String>, Option<String>, Option<Vec<f32>>)], cx: &mut AsyncApp) -> Result<Vec<Value>> {
        let near = |a: &[f32], b: &[f32]| a.len() == 4 && b.len() == 4 && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1.);
        let mut seen = vec![];
        for _ in 0..80 {
            seen.clear();
            let mut all = true;
            for (handle, (session, want_space, frame)) in opened.iter().zip(want) {
                draw(*handle, None, cx)?;
                let native = handle.update(cx, |c, _, _| c.native())?;
                let at: Vec<f32> = wheel_gpui::appkit::window::frame(native.ns_view()).map(|p| p.frame.iter().map(|v| *v as f32).collect()).unwrap_or_default();
                let (on, space) = shown(*handle, cx)?;
                all &= session.as_ref().is_none_or(|s| on.as_ref() == Some(s)) && want_space.as_ref().is_none_or(|s| space.as_ref() == Some(s)) && frame.as_ref().is_none_or(|f| near(f, &at));
                seen.push(json!({"session": on, "space": space, "frame": at}));
            }
            if all {
                return Ok(seen);
            }
            tick(cx, 100).await;
        }
        anyhow::bail!("the reopened windows never settled: want {want:?}, saw {seen:?}")
    }
    let close_all = |opened: &[ClientWindow], cx: &mut AsyncApp| -> Result<()> {
        for handle in opened {
            handle.update(cx, |_, w, _| w.remove_window())?;
        }
        Ok(())
    };
    let plan = saved.launch_plan();
    let opened = cx.update(|app| wheel_gpui::open_saved(app, endpoint.clone(), None, hidden, &saved))?;
    ensure!(opened.len() == 3, "opening the saved windows opened {} window(s), not 2 and a little one", opened.len());
    // What each reopened window must show, from the frames this check measured, not from the plan.
    let want: Vec<(Option<String>, Option<String>, Option<Vec<f32>>)> = plan.iter().map(|l| match l {
        wheel_gpui::saved::Launch::Main(w) => {
            let frame = if w.session.as_deref() == Some(sessions.1.as_str()) { frames.1 } else { frames.0 };
            (w.session.clone(), None, Some(frame.to_vec()))
        }
        wheel_gpui::saved::Launch::Little(l) => (None, Some(l.space.clone()), Some(little_frame.clone())),
    }).collect();
    let reopened = settle(&opened, &want, cx).await?;
    // The zoom is applied by the first layout, which can arrive after the session and frame.
    let mut views = vec![];
    for _ in 0..50 {
        views.clear();
        for handle in &opened {
            draw(*handle, None, cx)?;
            views.push(handle.update(cx, |c, _, _| (c.win.mode.clone(), c.state_json()["grid_motion"]["zoomed"].clone()))?);
        }
        if views.iter().all(|v| v.0 == "spaces") && views.iter().any(|v| v.1 == json!(zoom_pane)) {
            break;
        }
        tick(cx, 100).await;
    }
    let mut zoom_log = vec![];
    for handle in &opened {
        zoom_log.push(handle.update(cx, |c, _, _| (c.window_id().to_owned(), c.state_json()["active"].clone(), c.toast_log.iter().filter(|l| l.contains("zoom")).cloned().collect::<Vec<_>>()))?);
    }
    ensure!(views.iter().all(|v| v.0 == "spaces") && views.iter().any(|v| v.1 == json!(zoom_pane)), "the reopened windows did not show Spaces for the saved mode and the zoom on {zoom_pane}: {views:?}, {zoom_log:?}");
    close_all(&opened, cx)?;
    handles.1.update(cx, |c, _, cx| { c.toggle_zoom(&zoom_pane); cx.notify() })?;
    handles.0.update(cx, |c, _, cx| { c.set_mode("spaces"); cx.notify() })?;
    draw(handles.0, None, cx)?;
    draw(handles.1, None, cx)?;
    // Off: the file says so, and the same launch opens one window on the focused window's session.
    cx.update(|_| wheel_gpui::saved::set_restores(false));
    let off = Saved::load(Some(&file));
    ensure!(!off.restore, "turning Restore windows at launch off left the file at {off:?}");
    let focused_session = off.windows.iter().find(|w| w.focused).and_then(|w| w.session.clone());
    let one = cx.update(|app| wheel_gpui::open_saved(app, endpoint, None, hidden, &off))?;
    ensure!(one.len() == 1, "with the setting off, launch opened {} windows", one.len());
    let collapsed = settle(&one, &[(focused_session.clone(), None, None)], cx).await?;
    close_all(&one, cx)?;
    close_all(&[little], cx)?;
    cx.update(|_| wheel_gpui::saved::set_restores(true));
    for _ in 0..10 {
        tick(cx, 100).await;
    }
    let after = Saved::load(Some(&file));
    ensure!(after.restore && after.windows.len() == 2 && after.littles.is_empty(), "after closing the reopened windows the file holds {after:?}");
    Ok(json!({
        "saved": saved.windows.iter().map(|w| json!({"session": w.session, "active": w.active, "place": w.place, "focused": w.focused})).collect::<Vec<_>>(),
        "saved_little": {"space": little_saved.space, "place": little_saved.place},
        "reopened": reopened, "off": {"restore": off.restore, "focused_session": focused_session, "opened": collapsed}, "file_after": after.windows.len(),
    }))
}
async fn menu_bar_check(agent: &str, connection: &mut Connection, layouts: &mut usize, window: ClientWindow, output: &std::path::Path, cx: &mut AsyncApp) -> Result<Value> {
    let menu = app_menu_bar(cx)?;
    let state = |cx: &mut AsyncApp| menu.update(cx, |m, cx| m.state_json(cx));
    let mut menu_state = Value::Null;
    for _ in 0..100 {
        pump(connection, 100, layouts, window, cx).await?;
        menu_state = state(cx);
        if menu_state["up"] == true && menu_state["cards"].as_array().is_some_and(|c| !c.is_empty()) {
            break;
        }
    }
    ensure!(menu_state["up"] == true, "the menu bar's connection never came up: {menu_state}");
    ensure!(menu_state["item"]["status_item"] == true && menu_state["item"]["in_menu_bar"] == false && menu_state["item"]["template"] == true,
        "the status item is missing, in the menu bar during a hidden check, or not a template image: {}", menu_state["item"]);
    ensure!(menu_state["item"]["label"] == menu_state["told"]["label"] && menu_state["item"]["label"].as_str().is_some_and(|l| l.starts_with("Wheel")),
        "the item reads {} to VoiceOver, the menu bar told it {}", menu_state["item"]["label"], menu_state["told"]["label"]);
    // The item's image in each state, drawn at 2x as the menu bar draws it: no badge, 1, 9+ and the update dot.
    let mut icons = serde_json::Map::new();
    for (name, count, update) in [("none", 0, false), ("one", 1, false), ("twelve", 12, false), ("update", 0, true), ("twelve-update", 12, true)] {
        let icon = wheel_gpui::appkit::status_item::icon(count, update);
        let png = wheel_gpui::appkit::png(&icon, 2.).ok_or_else(|| anyhow::anyhow!("the {name} icon drew no PNG"))?;
        std::fs::write(output.join(format!("menubar-icon-{name}.png")), &png)?;
        let drawn = image::load_from_memory(&png)?.to_rgba8();
        let inked = drawn.pixels().filter(|p| p[3] > 0).count();
        ensure!(icon.isTemplate() && inked > 0, "the {name} icon is blank or not a template: {inked} inked pixels");
        icons.insert(name.into(), json!({"points": [icon.size().width, icon.size().height], "pixels": [drawn.width(), drawn.height()], "inked": inked}));
    }
    let width = |n: &str| icons[n]["points"][0].as_f64().unwrap_or(0.);
    ensure!(width("none") < width("one") && width("one") <= width("twelve") && width("none") < width("update"), "the badge and the dot widen the mark: {icons:?}");
    // Every session's spaces, in wheeld's order, as the window's own layout lists them.
    let (sessions, _) = window.update(cx, |c, _, _| c.layout_lists())?;
    let listed: Vec<(String, Vec<String>)> = menu_state["cards"].as_array().unwrap().iter()
        .map(|c| (c["session"].as_str().unwrap_or("").to_owned(), c["rows"].as_array().unwrap().iter().map(|r| r["space"].as_str().unwrap_or("").to_owned()).collect())).collect();
    let want: Vec<(String, Vec<String>)> = sessions.iter().map(|s| (s.id.clone(), s.spaces.clone())).collect();
    ensure!(listed == want, "the popover's cards list {listed:?}, wheeld's sessions hold {want:?}");
    // The badge counts the spaces in sessions no window shows and in ownerless little windows.
    let spaces_now = window.update(cx, |c, _, _| c.layout_lists().1)?;
    let background = wheel_gpui::windows::with(|r| wheel_gpui::windows::ls(r, wheel_gpui::daemon::LOCAL, &sessions, &spaces_now)["background"].as_array().map(|a| a.len()).unwrap_or(0)
        + r.littles.iter().filter(|l| l.owner.is_none()).count());
    ensure!(menu_state["item"]["badge"].as_u64() == Some(background as u64), "the item's badge reads {}, the windows leave {background} spaces unshown", menu_state["item"]["badge"]);
    let badge_before = menu_state["item"]["badge"].clone();
    // A permission the fixture agent raises counts in the row of the space holding it.
    connection.send.send(wheel_gpui::daemon::frame(&ClientMsg::AgentSend { req: None, agent: agent.to_owned(), text: "permission".into() }))?;
    let mut waiting_state = Value::Null;
    for _ in 0..300 {
        pump(connection, 100, layouts, window, cx).await?;
        waiting_state = state(cx);
        // Both connections hear the request: the menu bar's own and the window's.
        if waiting_state["waiting"].as_u64().unwrap_or(0) > 0 && window.update(cx, |c, _, _| !c.perms.is_empty())? {
            break;
        }
    }
    let fixture_waiting = window.update(cx, |c, _, _| c.perms.len())?;
    let row_waiting: u64 = waiting_state["cards"].as_array().unwrap().iter().flat_map(|c| c["rows"].as_array().unwrap().iter()).map(|r| r["waiting"].as_u64().unwrap_or(0)).sum();
    ensure!(fixture_waiting > 0 && waiting_state["waiting"].as_u64() == Some(fixture_waiting as u64) && row_waiting == fixture_waiting as u64,
        "the fixture has {fixture_waiting} permission(s) waiting; the menu bar holds {} and its rows count {row_waiting}", waiting_state["waiting"]);
    // The popover opens as the item's click opens it, and draws the cards.
    let clicked = cx.update(|cx| menu.update(cx, |m, _| m.press_item()));
    let mut open_state = Value::Null;
    for _ in 0..50 {
        tick(cx, 100).await;
        open_state = state(cx);
        if open_state["popover"]["open"] == true {
            break;
        }
    }
    ensure!(open_state["popover"]["open"] == true, "pressing the status item ({clicked}) opened no popover: {}", open_state["popover"]);
    let popover = menu.update(cx, |m, _| m.popover()).ok_or_else(|| anyhow::anyhow!("no popover handle"))?;
    let popover_any: gpui::AnyWindowHandle = popover.into();
    // The popover fits the height its content measures (fit_window), keeping its top edge.
    open_state = popover_settle(popover_any, &menu, cx, popover_fitted).await;
    ensure!(popover_fitted(&open_state), "the popover never fitted its content: {}", open_state["popover"]);
    let picture = output.join("client-menubar-popover.png");
    let drawn = popover_any.update(cx, |_, w, cx| -> Result<(u32, u32)> {
        w.draw(cx).clear();
        let image = w.render_to_image()?;
        image.save(&picture)?;
        Ok((image.width(), image.height()))
    })??;
    let frame_h = open_state["popover"]["frame"][3].as_f64().unwrap_or(0.);
    ensure!((frame_h - open_state["height"].as_f64().unwrap_or(-1.)).abs() < 1., "the popover is {frame_h} tall, its closed server line and cards need {}", open_state["height"]);
    let server_line = server_line_check(popover_any, &menu, window, output, frame_h, cx).await?;
    let open_state = state(cx);
    let frame_h = open_state["popover"]["frame"][3].as_f64().unwrap_or(0.);
    // New Window: a press and release on its row, as the person clicks it.
    let windows_before = wheel_gpui::windows::with(|r| r.windows.len());
    let new_y = frame_h as f32 - wheel_gpui::menubar::PAD - 2. * wheel_gpui::menubar::ROW - wheel_gpui::menubar::ROW_GAP + wheel_gpui::menubar::ROW / 2.;
    let at = gpui::point(gpui::px(wheel_gpui::menubar::WIDTH / 2.), gpui::px(new_y));
    popover_any.update(cx, |_, w, cx| {
        w.dispatch_event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at, pressed_button: None, modifiers: Default::default() }), cx);
        w.draw(cx).clear();
        w.dispatch_event(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: gpui::MouseButton::Left, position: at, modifiers: Default::default(), click_count: 1, first_mouse: false }), cx);
        w.dispatch_event(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: gpui::MouseButton::Left, position: at, modifiers: Default::default(), click_count: 1 }), cx);
    })?;
    let mut windows_after = windows_before;
    for _ in 0..50 {
        tick(cx, 100).await;
        windows_after = wheel_gpui::windows::with(|r| r.windows.len());
        if windows_after > windows_before {
            break;
        }
    }
    ensure!(windows_after == windows_before + 1, "New Window left {windows_after} windows open, {windows_before} before");
    let after_new = state(cx);
    let popover_window_open = popover_any.update(cx, |_, _, _| ()).is_ok();
    ensure!(after_new["popover"]["open"] == false && !popover_window_open, "the popover stayed open after New Window: handle held {}, window open {popover_window_open}", after_new["popover"]["open"]);
    // The pairing row and Settings… (wheel-ynjo.7.4.3, 7.4.6): the popover opened again copies the
    // code through the menu bar's own connection and opens no window, and Settings… opens the
    // focused window's Settings and closes the popover.
    let pairing = {
        cx.update(|cx| menu.update(cx, |m, _| m.press_item()));
        let mut reopened = Value::Null;
        for _ in 0..50 {
            tick(cx, 100).await;
            reopened = state(cx);
            if reopened["popover"]["open"] == true {
                break;
            }
        }
        ensure!(reopened["popover"]["open"] == true, "the popover did not open again: {}", reopened["popover"]);
        let popover: gpui::AnyWindowHandle = menu.update(cx, |m, _| m.popover()).ok_or_else(|| anyhow::anyhow!("no popover handle"))?.into();
        let shown = popover_settle(popover, &menu, cx, |s| popover_fitted(s) && s["popover"]["controls"]["pairing-copy"].is_array() && s["pairing"]["disabled"].is_null()).await;
        ensure!(popover_fitted(&shown) && shown["pairing"]["disabled"].is_null() && shown["popover"]["controls"]["pairing-copy"].is_array()
            && shown["popover"]["controls"]["settings"].is_array() && shown["popover"]["controls"]["pairing-qr"].is_array(),
            "the pairing row reads disabled {} with controls {}", shown["pairing"]["disabled"], shown["popover"]["controls"]);
        let row_is_address = shown["pairing"]["row"].as_str().is_some_and(|r| r.starts_with("wss://"));
        ensure!(row_is_address, "the pairing row's second line is not an address");
        let height = shown["popover"]["frame"][3].as_f64().unwrap_or(0.);
        ensure!((height - shown["height"].as_f64().unwrap_or(-1.)).abs() < 1., "the popover is {height} tall, its rows need {}", shown["height"]);
        let target = cx.update(|cx| wheel_gpui::view::focused_client(cx)).ok_or_else(|| anyhow::anyhow!("no focused window"))?;
        let copied_before = wheel_gpui::view::copied_pairing_code();
        let windows_before_copy = wheel_gpui::windows::with(|r| r.windows.len());
        let picture = output.join("client-menubar-pairing.png");
        popover_picture(popover, &picture, cx)?;
        popover_press(popover, &shown, "pairing-copy", cx)?;
        let mut copied = None;
        for _ in 0..100 {
            tick(cx, 100).await;
            copied = wheel_gpui::view::copied_pairing_code();
            if copied.is_some() && copied != copied_before {
                break;
            }
        }
        ensure!(copied.is_some() && copied != copied_before, "Copy pairing code in the popover copied nothing (had a code before: {})", copied_before.is_some());
        ensure!(wheel_gpui::windows::with(|r| r.windows.len()) == windows_before_copy, "Copy pairing code opened a window");
        let copy_line = menu_log_line(&menu, "pairing code copied", cx);
        ensure!(copy_line.as_deref().is_some_and(|l| l.contains("\"copied\":true")), "the concealed item was not written: {copy_line:?}");
        let after_copy = popover_settle(popover, &menu, cx, |s| s["popover"]["controls"]["settings"].is_array()).await;
        ensure!(after_copy["popover"]["open"] == true, "the popover closed after Copy");
        let settings_before = target.update(cx, |c, _, _| c.settings_open)?;
        ensure!(!settings_before, "the focused window's Settings was open before Settings…");
        popover_press(popover, &after_copy, "settings", cx)?;
        let mut opened = false;
        for _ in 0..50 {
            tick(cx, 100).await;
            opened = target.update(cx, |c, _, _| c.settings_open)?;
            if opened && state(cx)["popover"]["open"] == false {
                break;
            }
        }
        let popover_gone = popover.update(cx, |_, _, _| ()).is_err();
        ensure!(opened && popover_gone && state(cx)["popover"]["open"] == false, "Settings… opened Settings {opened}, closed the popover {popover_gone}");
        target.update(cx, |c, _, cx| {
            c.close_settings();
            cx.notify();
        })?;
        // Show QR code: the focused window's pairing window opens and the popover closes.
        cx.update(|cx| menu.update(cx, |m, _| m.press_item()));
        let mut again = Value::Null;
        for _ in 0..50 {
            tick(cx, 100).await;
            again = state(cx);
            if again["popover"]["open"] == true {
                break;
            }
        }
        ensure!(again["popover"]["open"] == true, "the popover did not open for Show QR code: {}", again["popover"]);
        let popover: gpui::AnyWindowHandle = menu.update(cx, |m, _| m.popover()).ok_or_else(|| anyhow::anyhow!("no popover handle"))?.into();
        let ready = popover_settle(popover, &menu, cx, |s| popover_fitted(s) && s["popover"]["controls"]["pairing-qr"].is_array()).await;
        ensure!(ready["popover"]["controls"]["pairing-qr"].is_array(), "no Show QR code control: {}", ready["popover"]["controls"]);
        popover_press(popover, &ready, "pairing-qr", cx)?;
        let mut qr_open = false;
        for _ in 0..100 {
            tick(cx, 100).await;
            qr_open = target.update(cx, |c, _, _| c.pairing.open && !c.pairing.window_tokens.is_empty())?;
            if qr_open && state(cx)["popover"]["open"] == false {
                break;
            }
        }
        let qr_popover_gone = popover.update(cx, |_, _, _| ()).is_err();
        ensure!(qr_open && qr_popover_gone, "Show QR code opened the pairing window with a code {qr_open}, closed the popover {qr_popover_gone}");
        target.update(cx, |c, _, cx| {
            c.close_pairing_window();
            cx.notify();
        })?;
        json!({"row_is_address": row_is_address, "height": height, "copied": true, "copy_line": copy_line, "popover_stayed": true, "settings_opened": opened, "popover_closed": popover_gone,
            "qr_window_opened": qr_open, "qr_popover_closed": qr_popover_gone, "picture": picture})
    };
    let space_rows = space_rows_check(&menu, output, cx).await?;
    // A Dock click with every window minimised (wheel-ynjo.7.6): AppKit finds no visible window and
    // GPUI calls `reopen` though windows are open; it opens one on the first session no window shows.
    let windows_before_dock = wheel_gpui::windows::with(|r| r.windows.len());
    let (sessions_now, _) = window.update(cx, |c, _, _| c.layout_lists())?;
    let dock_session = wheel_gpui::windows::with(|r| {
        sessions_now.iter().find(|s| !r.shows_session(wheel_gpui::daemon::LOCAL, &s.id)).map(|s| s.id.clone()).or_else(|| r.focused().and_then(|w| w.session.clone()))
    });
    cx.update(|cx| wheel_gpui::view::reopen(cx));
    let mut windows_after_dock = windows_before_dock;
    for _ in 0..50 {
        tick(cx, 100).await;
        windows_after_dock = wheel_gpui::windows::with(|r| r.windows.len());
        if windows_after_dock > windows_before_dock {
            break;
        }
    }
    let dock_opened = wheel_gpui::windows::with(|r| r.windows.last().and_then(|w| w.session.clone()));
    ensure!(windows_after_dock == windows_before_dock + 1 && dock_opened == dock_session,
        "a Dock click with {windows_before_dock} window(s) open and none visible left {windows_after_dock} open, the newest on {dock_opened:?}; wanted one more, on {dock_session:?}");
    // Answer the permission, so the fixture is left as it was.
    let answered = window.update(cx, |c, _, cx| {
        let perm = c.perms.first().cloned();
        if let Some(perm) = &perm && let Some(option) = perm.options.iter().find(|o| o.kind.starts_with("reject")).or(perm.options.first()) {
            c.answer_perm(&perm.id, &option.id);
        }
        cx.notify();
        perm.map(|p| p.id)
    })?;
    // Closing every window leaves the app running with its item, its connection and its counts.
    let handles: Vec<gpui::AnyWindowHandle> = cx.update(|cx| cx.windows());
    for handle in &handles {
        let _ = handle.update(cx, |_, w, _| w.remove_window());
    }
    for _ in 0..50 {
        tick(cx, 100).await;
        if cx.update(|cx| cx.windows().is_empty()) && state(cx)["waiting"] == 0 {
            break;
        }
    }
    let open_windows = cx.update(|cx| cx.windows().len());
    let still = state(cx);
    ensure!(open_windows == 0 && still["item"]["status_item"] == true && still["up"] == true,
        "after closing every window: {open_windows} windows, the menu bar reads {still}");
    let every_space: usize = still["cards"].as_array().unwrap().iter().map(|c| c["rows"].as_array().map(|r| r.len()).unwrap_or(0)).sum();
    ensure!(still["item"]["badge"].as_u64() == Some(every_space as u64), "with no window, every space ({every_space}) is unshown; the badge reads {}", still["item"]["badge"]);
    let closed_copy = closed_copy_check(&menu, cx).await?;
    Ok(json!({"item": menu_state["item"], "icons": icons, "cards": menu_state["cards"], "badge_before": badge_before, "background_counted": background,
        "fixture_waiting": fixture_waiting, "rows_waiting": row_waiting, "dock_while_waiting": waiting_state["item"]["dock"], "answered": answered,
        "popover": {"frame": open_state["popover"]["frame"], "height": open_state["height"], "picture": picture, "pixels": [drawn.0, drawn.1]},
        "new_window": {"before": windows_before, "after": windows_after, "popover_closed": after_new["popover"]["open"] == false},
        "pairing": pairing,
        "space_rows": space_rows,
        "server_line": server_line,
        "dock_reopen": {"before": windows_before_dock, "after": windows_after_dock, "session": dock_opened, "wanted": dock_session},
        "all_closed": {"windows": open_windows, "running": true, "badge": still["item"]["badge"], "label": still["item"]["label"], "spaces": every_space, "copy": closed_copy},
        "log": still["log"]}))
}

/// The newest line of the menu bar's log that starts with `prefix`.
fn menu_log_line(menu: &gpui::Entity<wheel_gpui::view::MenuBar>, prefix: &str, cx: &mut AsyncApp) -> Option<String> {
    menu.update(cx, |m, cx| m.state_json(cx))["log"].as_array().and_then(|l| l.iter().rev().filter_map(|l| l.as_str()).find(|l| l.starts_with(prefix)).map(str::to_owned))
}

/// How many lines of the menu bar's log start with `prefix`.
fn menu_log_count(menu: &gpui::Entity<wheel_gpui::view::MenuBar>, prefix: &str, cx: &mut AsyncApp) -> usize {
    menu.update(cx, |m, cx| m.state_json(cx))["log"].as_array().map(|l| l.iter().filter_map(|l| l.as_str()).filter(|l| l.starts_with(prefix)).count()).unwrap_or(0)
}

/// Copy pairing code with every window closed (wheel-ynjo.7.4.6): the popover's button copies
/// through the menu bar's own connection, no window opens, and AppKit writes the concealed item.
async fn closed_copy_check(menu: &gpui::Entity<wheel_gpui::view::MenuBar>, cx: &mut AsyncApp) -> Result<Value> {
    let state = |cx: &mut AsyncApp| menu.update(cx, |m, cx| m.state_json(cx));
    ensure!(wheel_gpui::windows::with(|r| r.windows.len()) == 0, "a window is open before the copy");
    cx.update(|cx| menu.update(cx, |m, _| m.press_item()));
    let mut opened = Value::Null;
    for _ in 0..50 {
        tick(cx, 100).await;
        opened = state(cx);
        if opened["popover"]["open"] == true {
            break;
        }
    }
    ensure!(opened["popover"]["open"] == true, "the popover did not open with no window: {}", opened["popover"]);
    let popover: gpui::AnyWindowHandle = menu.update(cx, |m, _| m.popover()).ok_or_else(|| anyhow::anyhow!("no popover handle"))?.into();
    let shown = popover_settle(popover, menu, cx, |s| popover_fitted(s) && s["popover"]["controls"]["pairing-copy"].is_array() && s["pairing"]["disabled"].is_null()).await;
    ensure!(shown["pairing"]["disabled"].is_null() && shown["popover"]["controls"]["pairing-copy"].is_array(), "with no window the pairing row reads disabled {}", shown["pairing"]["disabled"]);
    let before = wheel_gpui::view::copied_pairing_code();
    let copies_before = menu_log_count(menu, "pairing code copied", cx);
    // Two presses before wheeld answers are one copy; the second is logged and ignored.
    popover_press(popover, &shown, "pairing-copy", cx)?;
    popover_press(popover, &shown, "pairing-copy", cx)?;
    let mut copied = None;
    for _ in 0..100 {
        tick(cx, 100).await;
        copied = wheel_gpui::view::copied_pairing_code();
        if copied.is_some() && copied != before {
            break;
        }
    }
    ensure!(copied.is_some() && copied != before, "Copy pairing code with no window copied nothing (had a code before: {})", before.is_some());
    let windows = wheel_gpui::windows::with(|r| r.windows.len());
    ensure!(windows == 0, "Copy pairing code with no window opened {windows} window(s)");
    tick(cx, 500).await;
    let line = menu_log_line(menu, "pairing code copied", cx);
    ensure!(line.as_deref().is_some_and(|l| l.contains("\"copied\":true")), "the concealed item was not written: {line:?}");
    let copies = menu_log_count(menu, "pairing code copied", cx) - copies_before;
    let ignored = menu_log_count(menu, "popover: pairing copy already in flight", cx);
    ensure!(copies == 1 && ignored >= 1, "two quick presses made {copies} copies and {ignored} ignored line(s); the menu logged {:?}", menu.update(cx, |m, cx| m.state_json(cx))["log"]);
    Ok(json!({"windows": windows, "copied": true, "line": line, "copies_from_two_presses": copies, "second_press_ignored": ignored}))
}

/// The popover's rows and cards act (wheel-ynjo.7.4.4): a click on a row's name shows its space in
/// a window, the hovered row's Little Window button opens it in a little one, a right-click opens
/// the space's menu (Rename runs in the window holding it), and a card's New Window and Close
/// buttons open a window on the session and ask before closing it.
async fn space_rows_check(menu: &gpui::Entity<wheel_gpui::view::MenuBar>, output: &std::path::Path, cx: &mut AsyncApp) -> Result<Value> {
    let state = |cx: &mut AsyncApp| menu.update(cx, |m, cx| m.state_json(cx));
    cx.update(|cx| menu.update(cx, |m, _| m.press_item()));
    let mut reopened = Value::Null;
    for _ in 0..50 {
        tick(cx, 100).await;
        reopened = state(cx);
        if reopened["popover"]["open"] == true {
            break;
        }
    }
    ensure!(reopened["popover"]["open"] == true, "the popover did not open for the rows: {}", reopened["popover"]);
    let popover: gpui::AnyWindowHandle = menu.update(cx, |m, _| m.popover()).ok_or_else(|| anyhow::anyhow!("no popover handle"))?.into();
    let ready = popover_settle(popover, &menu, cx, |s| popover_fitted(s) && s["popover"]["controls"].as_object().is_some_and(|c| c.keys().any(|k| k.starts_with("row-")))).await;
    let rows: Vec<(String, String, bool)> = ready["cards"].as_array().unwrap().iter()
        .flat_map(|c| c["rows"].as_array().unwrap().iter().map(move |r| (c["session"].as_str().unwrap_or("").to_owned(), r["space"].as_str().unwrap_or("").to_owned(), r["shown"] == true && r["in_little"] == false)))
        .collect();
    let (session, space) = rows.iter().find(|(_, _, shown)| !shown).map(|(n, s, _)| (n.clone(), s.clone()))
        .ok_or_else(|| anyhow::anyhow!("every row's space is shown already: {:?}", rows))?;
    // A click on its name: a window of its session shows it.
    popover_press(popover, &ready, &format!("row-{space}"), cx)?;
    let mut shown_in = None;
    for _ in 0..50 {
        tick(cx, 100).await;
        shown_in = wheel_gpui::windows::with(|r| r.windows.iter().find(|w| w.active.as_deref() == Some(space.as_str())).map(|w| w.id.clone()));
        if shown_in.is_some() {
            break;
        }
    }
    ensure!(shown_in.is_some(), "clicking the row of {space} showed it in no window");
    let after_click = popover_settle(popover, &menu, cx, |s| s["cards"].as_array().unwrap().iter().flat_map(|c| c["rows"].as_array().unwrap().iter()).any(|r| r["space"] == space.as_str() && r["shown"] == true)).await;
    let row_shown = after_click["cards"].as_array().unwrap().iter().flat_map(|c| c["rows"].as_array().unwrap().iter()).any(|r| r["space"] == space.as_str() && r["shown"] == true);
    ensure!(row_shown, "the row of {space} has no shown dot after its window showed it");
    // The pointer over the row shows its Little Window button; pressing it opens a little window.
    popover_hover(popover, &after_click, &format!("row-{space}"), cx)?;
    let little_name = format!("little-{space}");
    let hovered = popover_settle(popover, &menu, cx, |s| s["popover"]["controls"][little_name.as_str()].is_array()).await;
    ensure!(hovered["popover"]["controls"][little_name.as_str()].is_array(), "hovering the row of {space} showed no Little Window button: {}", hovered["popover"]["controls"]);
    let hover_picture = output.join("client-menubar-row-hover.png");
    popover_picture(popover, &hover_picture, cx)?;
    popover_press(popover, &hovered, &little_name, cx)?;
    let mut little = None;
    for _ in 0..50 {
        tick(cx, 100).await;
        little = wheel_gpui::windows::with(|r| r.little_showing(wheel_gpui::daemon::LOCAL, &space).map(|l| (l.id.clone(), l.owner.clone())));
        if little.is_some() {
            break;
        }
    }
    ensure!(little.is_some(), "the Little Window button opened no little window for {space}");
    let dimmed_state = popover_settle(popover, &menu, cx, |s| s["cards"].as_array().unwrap().iter().flat_map(|c| c["rows"].as_array().unwrap().iter()).any(|r| r["space"] == space.as_str() && r["in_little"] == true)).await;
    let dimmed_row = dimmed_state["cards"].as_array().unwrap().iter().flat_map(|c| c["rows"].as_array().unwrap().iter()).find(|r| r["space"] == space.as_str()).cloned().unwrap_or(Value::Null);
    let owned = little.as_ref().is_some_and(|(_, owner)| owner.is_some());
    ensure!(dimmed_row["in_little"] == true && dimmed_row["dimmed"] == owned, "the row of {space} in a little window (owned {owned}) reads {dimmed_row}");
    // A right-click opens the space's menu; Rename Space… opens the rename in the window holding it.
    popover_right_press(popover, &dimmed_state, &format!("row-{space}"), cx)?;
    let menu_open = popover_settle(popover, &menu, cx, |s| s["space_menu"]["space"] == space.as_str()).await;
    let built = menu_open["space_menu"]["built"].clone();
    let titles: Vec<String> = built.as_array().map(|a| a.iter().filter_map(|i| i["title"].as_str().map(str::to_owned)).collect()).unwrap_or_default();
    ensure!(menu_open["space_menu"]["space"] == space.as_str() && titles.iter().any(|t| t == "Go to Little Window") && titles.iter().any(|t| t == "Rename Space…"),
        "the right-click opened the menu {} for {space}", menu_open["space_menu"]);
    // The window holding it (WindowLayout.window(holding:)): the focused one when it shows the session.
    let holder = wheel_gpui::windows::with(|r| {
        let holds = |w: &&wheel_gpui::windows::Record| w.session.as_deref() == Some(session.as_str());
        r.focused().filter(holds).or_else(|| r.windows.iter().find(holds)).map(|w| w.id.clone())
    }).ok_or_else(|| anyhow::anyhow!("no window shows session {session}"))?;
    cx.update(|cx| menu.update(cx, |m, _| m.choose_context_menu("rename")));
    let holder_handle = cx.update(|_| wheel_gpui::window_handle(&holder)).ok_or_else(|| anyhow::anyhow!("no handle for window {holder}"))?;
    let mut renaming = None;
    for _ in 0..50 {
        tick(cx, 100).await;
        renaming = holder_handle.update(cx, |c, _, _| c.rename.as_ref().map(|r| r.space.clone()))?;
        if renaming.is_some() {
            break;
        }
    }
    ensure!(renaming.as_deref() == Some(space.as_str()), "Rename Space… from the row's menu opened the rename for {renaming:?} in window {holder}");
    holder_handle.update(cx, |c, _, cx| {
        c.cancel_rename();
        cx.notify();
    })?;
    // The card's New Window: one more window, on the card's session.
    let ready = popover_settle(popover, &menu, cx, |s| s["popover"]["controls"][format!("new-window-{session}").as_str()].is_array()).await;
    let windows_before = wheel_gpui::windows::with(|r| r.windows.len());
    popover_press(popover, &ready, &format!("new-window-{session}"), cx)?;
    let mut opened_on = None;
    for _ in 0..50 {
        tick(cx, 100).await;
        opened_on = wheel_gpui::windows::with(|r| (r.windows.len() > windows_before).then(|| r.windows.last().and_then(|w| w.session.clone())).flatten());
        if opened_on.is_some() {
            break;
        }
    }
    ensure!(opened_on.as_deref() == Some(session.as_str()), "the card's New Window opened a window on {opened_on:?}, wanted {session}");
    // The card's Close asks in an alert only while something in the session runs, so a terminal beside the row's
    // space runs `sleep` first; Cancel keeps the session, and the terminal closes after.
    let wheel = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(std::env::var("WHEEL_CLIENT_CLI")?)
            .args(["--url", &default_url(), "--token-file", &default_token_file().to_string_lossy()]).args(args).output()?;
        ensure!(out.status.success(), "wheel {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let beside = wheel(&["pane", "ls"])?.lines().find_map(|l| l.split_whitespace().collect::<Vec<_>>().get(..2).filter(|f| f[0] == space).map(|f| f[1].to_owned()))
        .ok_or_else(|| anyhow::anyhow!("space {space} lists no pane"))?;
    let runner = wheel(&["pane", "split", &beside, "right"])?.lines().last().unwrap_or_default().trim().to_owned();
    wheel(&["pane", "kind", &runner, "terminal"])?;
    tick(cx, 800).await;
    wheel(&["term", "send", &runner, "sleep 601", "--enter"])?;
    for _ in 0..50 {
        tick(cx, 100).await;
        if wheel(&["status", "--json"])?.contains("sleep") {
            break;
        }
    }
    let ready = popover_settle(popover, &menu, cx, |s| s["popover"]["controls"][format!("close-session-{session}").as_str()].is_array()).await;
    popover_press(popover, &ready, &format!("close-session-{session}"), cx)?;
    let mut asked = Value::Null;
    for _ in 0..50 {
        tick(cx, 100).await;
        asked = cx.update(|cx| menu.update(cx, |m, _| m.dialogs_state()))["alert"].clone();
        if asked["id"] == format!("close-session:{session}").as_str() {
            break;
        }
    }
    ensure!(asked["id"] == format!("close-session:{session}").as_str() && asked["informative"].as_str().is_some_and(|i| i.contains("sleep is still running")),
        "the card's Close asked {asked}");
    cx.update(|cx| menu.update(cx, |m, _| m.answer_alert(1)));
    let answered_line = format!("alert close-session:{session} answered with button 1");
    let cancelled = popover_settle(popover, &menu, cx, |s| s["log"].as_array().is_some_and(|l| l.iter().any(|x| x == answered_line.as_str()))).await;
    let kept = cancelled["cards"].as_array().unwrap().iter().any(|c| c["session"] == session.as_str());
    ensure!(kept && cancelled["log"].as_array().is_some_and(|l| l.iter().any(|x| x == answered_line.as_str())), "Cancel in the close question: answered {}, session kept {kept}",
        cancelled["log"].as_array().is_some_and(|l| l.iter().any(|x| x == answered_line.as_str())));
    wheel(&["pane", "close", &runner])?;
    let picture = output.join("client-menubar-rows.png");
    popover_picture(popover, &picture, cx)?;
    cx.update(|cx| menu.update(cx, |m, cx| m.toggle_popover(None, cx)));
    Ok(json!({"space": space, "session": session, "click_showed_in": shown_in, "little": little.map(|(id, owner)| json!({"id": id, "owner": owner})), "dimmed": dimmed_row["dimmed"],
        "menu": titles, "rename_in": holder, "new_window_on": opened_on, "close_asked": asked["message"], "close_cancelled_kept": kept, "pictures": [hover_picture, picture]}))
}

/// The popover's frame is the height its content measured.
fn popover_fitted(s: &Value) -> bool {
    let (frame, content) = (s["popover"]["frame"][3].as_f64().unwrap_or(0.), s["popover"]["content_height"].as_f64().unwrap_or(-1.));
    content > 0. && (frame - content).abs() < 1.
}

/// Draw the popover and wait, up to 5 s, until the menu bar's state passes `until`; the last state.
async fn popover_settle(popover: gpui::AnyWindowHandle, menu: &gpui::Entity<wheel_gpui::view::MenuBar>, cx: &mut AsyncApp, until: impl Fn(&Value) -> bool) -> Value {
    let mut s = Value::Null;
    for _ in 0..50 {
        let _ = popover.update(cx, |_, w, cx| {
            w.draw(cx).clear();
        });
        tick(cx, 100).await;
        s = menu.update(cx, |m, cx| m.state_json(cx));
        if until(&s) {
            break;
        }
    }
    s
}

/// Press and release the popover's control `name` at its centre, as the person clicks it.
fn popover_press(popover: gpui::AnyWindowHandle, s: &Value, name: &str, cx: &mut AsyncApp) -> Result<()> {
    gpui_click(popover, popover_centre(s, name)?, gpui::MouseButton::Left, cx)
}

/// Move the pointer to the centre of the popover's control `name`, as the person hovers it.
fn popover_hover(popover: gpui::AnyWindowHandle, s: &Value, name: &str, cx: &mut AsyncApp) -> Result<()> {
    let at = popover_centre(s, name)?;
    popover.update(cx, |_, w, cx| {
        w.draw(cx).clear();
        w.dispatch_event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at, pressed_button: None, modifiers: Default::default() }), cx);
    })?;
    Ok(())
}

/// Right-press the popover's control `name` at its centre, as the person opens its menu.
fn popover_right_press(popover: gpui::AnyWindowHandle, s: &Value, name: &str, cx: &mut AsyncApp) -> Result<()> {
    gpui_click(popover, popover_centre(s, name)?, gpui::MouseButton::Right, cx)
}

fn popover_centre(s: &Value, name: &str) -> Result<gpui::Point<gpui::Pixels>> {
    let r: Vec<f32> = s["popover"]["controls"][name].as_array().map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.) as f32).collect()).unwrap_or_default();
    ensure!(r.len() == 4, "the popover has no {name} control: {}", s["popover"]["controls"]);
    Ok(gpui::point(gpui::px(r[0] + r[2] / 2.), gpui::px(r[1] + r[3] / 2.)))
}

fn popover_picture(popover: gpui::AnyWindowHandle, path: &std::path::Path, cx: &mut AsyncApp) -> Result<()> {
    popover.update(cx, |_, w, cx| -> Result<()> {
        w.draw(cx).clear();
        w.render_to_image()?.save(path)?;
        Ok(())
    })?
}

/// The menu bar's server line and the status item's right-click menu (wheel-ynjo.7.4.2), over the
/// fixture wheeld, whose control is `WHEEL_SERVER_STOP` and `WHEEL_SERVER_START` (each touches a
/// file and leaves wheeld running): the word, the details opened, Stop Server's question cancelled
/// and then answered, Start Server, the right-click menu stopped and running, Stop Server… asking
/// in an alert that is cancelled, and Restart Server from the menu running both commands.
async fn server_line_check(popover: gpui::AnyWindowHandle, menu: &gpui::Entity<wheel_gpui::view::MenuBar>, window: ClientWindow, output: &std::path::Path, closed_height: f64, cx: &mut AsyncApp) -> Result<Value> {
    let server_log = || wheel_gpui::view::server::with(|s| s.log.clone()).unwrap_or_default();
    let dialogs_state = |cx: &mut AsyncApp| menu.update(cx, |m, _| m.dialogs_state());
    let (stop_file, start_file) = (output.join("server.stop"), output.join("server.start"));
    let closed = menu.update(cx, |m, cx| m.state_json(cx));
    let word = closed["server"]["word"].as_str().unwrap_or_default().to_owned();
    ensure!(word.starts_with("Running") && closed["server"]["colour"] == "30d158" && closed["server"]["expanded"] == false,
        "over the fixture wheeld the server line reads {}", closed["server"]);
    // Pressing the line opens the details, and the popover grows to hold them.
    popover_press(popover, &closed, "server", cx)?;
    let open = popover_settle(popover, menu, cx, |s| s["server"]["expanded"] == true && popover_fitted(s)).await;
    let details: Vec<String> = open["server"]["details"].as_array().map(|a| a.iter().filter_map(|l| l.as_str().map(str::to_owned)).collect()).unwrap_or_default();
    let open_height = open["popover"]["frame"][3].as_f64().unwrap_or(0.);
    ensure!(open["server"]["expanded"] == true && popover_fitted(&open) && open_height > closed_height, "the details did not open: {} tall, {closed_height} closed; {}", open_height, open["popover"]);
    ensure!(details.iter().any(|l| l.starts_with("wheeld up ") && l.ends_with(" spaces")) && details.last().is_some_and(|l| l.contains("paired")),
        "the details read {details:?}");
    ensure!(open["popover"]["controls"]["stop"].is_array(), "no Stop Server under the details: {}", open["popover"]["controls"]);
    let picture_open = output.join("client-menubar-server.png");
    popover_picture(popover, &picture_open, cx)?;
    // Stop Server asks first; Cancel leaves it running.
    popover_press(popover, &open, "stop", cx)?;
    let asking = popover_settle(popover, menu, cx, |s| s["server"]["confirming"] == true && s["popover"]["controls"]["confirm-stop"].is_array()).await;
    ensure!(asking["server"]["confirming"] == true && asking["popover"]["controls"]["cancel"].is_array(), "Stop Server asked nothing: {}", asking["server"]);
    let picture_question = output.join("client-menubar-stop-question.png");
    popover_picture(popover, &picture_question, cx)?;
    popover_press(popover, &asking, "cancel", cx)?;
    let cancelled = popover_settle(popover, menu, cx, |s| s["server"]["confirming"] == false).await;
    ensure!(cancelled["server"]["confirming"] == false && cancelled["server"]["stopped_by_menu"] == false, "Cancel did not take the question back: {}", cancelled["server"]);
    // Asked again and answered: the stop command runs and the line reads Stopped.
    let _ = std::fs::remove_file(&stop_file);
    popover_press(popover, &cancelled, "stop", cx)?;
    let asking = popover_settle(popover, menu, cx, |s| s["popover"]["controls"]["confirm-stop"].is_array() && s["server"]["confirming"] == true).await;
    popover_press(popover, &asking, "confirm-stop", cx)?;
    let stopped = popover_settle(popover, menu, cx, |s| s["server"]["stopped_by_menu"] == true && s["popover"]["controls"]["start"].is_array()).await;
    let stopped_details = stopped["server"]["details"].clone();
    ensure!(stopped["server"]["stopped_by_menu"] == true && stopped["server"]["word"] == "Stopped" && stop_file.exists()
        && stopped_details[0].as_str().is_some_and(|l| l.starts_with("Stopped from this menu.")), "Stop Server ended with {} (stop command ran: {})", stopped["server"], stop_file.exists());
    let window_word = window.update(cx, |c, _, _| c.server_status_word().word)?;
    ensure!(window_word == "Stopped", "the window's word reads {window_word} after Stop Server");
    // The window says the server is stopped in place of its grid (ServerStoppedNotice).
    let window_notice = |cx: &mut AsyncApp| -> Result<Value> {
        draw(window, None, cx)?;
        Ok(window.update(cx, |c, _, _| c.state_json()["server"]["notice"].clone())?)
    };
    let mut notice = Value::Null;
    for _ in 0..50 {
        notice = window_notice(cx)?;
        if notice["grid_drawn"] == 0 {
            break;
        }
        tick(cx, 100).await;
    }
    ensure!(notice["title"] == "Wheel Server is stopped" && notice["hint"] == "Start it from the Wheel item in the menu bar." && notice["grid_drawn"] == 0,
        "the window shows {notice} while the server is stopped from the menu");
    let picture_notice = output.join("client-server-stopped-notice.png");
    draw(window, Some(picture_notice.clone()), cx)?;
    let picture_stopped = output.join("client-menubar-stopped.png");
    popover_picture(popover, &picture_stopped, cx)?;
    // The right-click menu while stopped: Start Server first.
    menu.update(cx, |m, _| m.press_item_right());
    let menu_stopped = popover_settle(popover, menu, cx, |s| s["status_menu"]["menu"][0] == "Start Server").await["status_menu"]["menu"].clone();
    ensure!(menu_stopped == json!(["Start Server", "Restart Server", "-", "Quit Wheel"]), "the right-click menu while stopped reads {menu_stopped}");
    // Start Server runs the start command and the line reads Running again.
    let _ = std::fs::remove_file(&start_file);
    popover_press(popover, &stopped, "start", cx)?;
    let started = popover_settle(popover, menu, cx, |s| s["server"]["stopped_by_menu"] == false && s["popover"]["controls"]["stop"].is_array()).await;
    ensure!(started["server"]["stopped_by_menu"] == false && started["server"]["word"].as_str().is_some_and(|w| w.starts_with("Running")) && start_file.exists(),
        "Start Server ended with {} (start command ran: {})", started["server"], start_file.exists());
    // Started again, the window draws its grid in place of the notice.
    let mut grid_back = 0;
    for _ in 0..50 {
        draw(window, None, cx)?;
        let (notice, drawn) = window.update(cx, |c, _, _| (c.state_json()["server"]["notice"].clone(), c.grid_drawn_count()))?;
        if notice.is_null() && drawn > 0 {
            grid_back = drawn;
            break;
        }
        tick(cx, 100).await;
    }
    ensure!(grid_back > 0, "Start Server left the window without its grid");
    // The right-click menu while running: Stop Server… asks in an alert; Cancel leaves it running.
    menu.update(cx, |m, _| m.press_item_right());
    let menu_running = popover_settle(popover, menu, cx, |s| s["status_menu"]["menu"][0] == "Stop Server…").await["status_menu"]["menu"].clone();
    ensure!(menu_running == json!(["Stop Server…", "Restart Server", "-", "Quit Wheel"]), "the right-click menu while running reads {menu_running}");
    menu.update(cx, |m, _| m.choose_status_menu("stop"));
    let mut alert = Value::Null;
    for _ in 0..50 {
        tick(cx, 100).await;
        alert = dialogs_state(cx)["alert"].clone();
        if alert.is_object() {
            break;
        }
    }
    let spaces = menu.update(cx, |m, cx| m.state_json(cx))["spaces"].as_u64().unwrap_or(0);
    ensure!(alert["message"] == "Stop Wheel Server?" && alert["informative"] == format!("Terminals and running agents in {spaces} spaces stop.") && alert["buttons"] == json!(["Stop Server", "Cancel"]),
        "Stop Server… from the menu asked {alert}");
    menu.update(cx, |m, _| m.answer_alert(1));
    let after_alert = popover_settle(popover, menu, cx, |s| s["log"].as_array().is_some_and(|l| l.iter().any(|l| l == "alert stop answered with button 1"))).await;
    ensure!(after_alert["server"]["stopped_by_menu"] == false && after_alert["server"]["busy"].is_null(), "cancelling the alert stopped the server: {}", after_alert["server"]);
    // Restart Server from the menu runs the stop and start commands.
    let _ = std::fs::remove_file(&stop_file);
    let _ = std::fs::remove_file(&start_file);
    let restarts_before = server_log().iter().filter(|l| *l == "server: restarted from the app").count();
    menu.update(cx, |m, _| m.choose_status_menu("restart"));
    for _ in 0..50 {
        tick(cx, 100).await;
        if server_log().iter().filter(|l| *l == "server: restarted from the app").count() > restarts_before {
            break;
        }
    }
    let restarts_after = server_log().iter().filter(|l| *l == "server: restarted from the app").count();
    ensure!(restarts_after == restarts_before + 1 && stop_file.exists() && start_file.exists(),
        "Restart Server from the menu: {restarts_before} restarts before, {restarts_after} after, stop ran {}, start ran {}", stop_file.exists(), start_file.exists());
    // Pressing the line again closes the details, and the popover shrinks back.
    let now = menu.update(cx, |m, cx| m.state_json(cx));
    popover_press(popover, &now, "server", cx)?;
    let closed_again = popover_settle(popover, menu, cx, |s| s["server"]["expanded"] == false && popover_fitted(s)).await;
    let closed_again_height = closed_again["popover"]["frame"][3].as_f64().unwrap_or(0.);
    ensure!((closed_again_height - closed_height).abs() < 1., "closing the details left the popover {closed_again_height} tall, {closed_height} before");
    let log = server_log();
    Ok(json!({"word": word, "colour": closed["server"]["colour"], "details": details, "heights": {"closed": closed_height, "open": open_height, "closed_again": closed_again_height},
        "stop_question": {"shown": asking["server"]["confirming"], "cancelled": cancelled["server"]["confirming"] == false},
        "stopped": {"word": stopped["server"]["word"], "details": stopped_details, "window_word": window_word, "stop_ran": true, "window_notice": notice, "notice_picture": picture_notice},
        "started": {"word": started["server"]["word"], "start_ran": true, "window_grid_panes": grid_back},
        "menu": {"stopped": menu_stopped, "running": menu_running}, "alert": alert, "restart": {"before": restarts_before, "after": restarts_after},
        "update_dot": closed["told"]["update"], "pictures": [picture_open, picture_question, picture_stopped],
        "log": log.iter().filter(|l| l.starts_with("server: ")).cloned().collect::<Vec<_>>()}))
}

/// The fixture wheeld as an older one: a loopback WebSocket in front of it that passes every frame
/// through and writes `protocol` in each `status` reply down to `protocol`. The rest of the reply
/// is the real wheeld's, so the client meets exactly what an older daemon's number looks like.
struct OlderProxy {
    url: String,
    port: u16,
    rewritten: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl OlderProxy {
    /// Proxy `upstream`, passing every `status` reply through `rewrite` first.
    fn start(upstream: &str, rewrite: fn(&mut Value)) -> Result<Self> {
        use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let (rewritten, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (count, stopping, upstream) = (rewritten.clone(), stop.clone(), upstream.to_owned());
        listener.set_nonblocking(true)?;
        std::thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let Ok(mut client) = tungstenite::accept(stream) else { continue };
                let Ok((mut server, _)) = tungstenite::connect(&upstream) else { continue };
                client.get_mut().set_read_timeout(Some(Duration::from_millis(20))).unwrap();
                if let tungstenite::stream::MaybeTlsStream::Plain(s) = server.get_mut() {
                    s.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
                }
                let timed_out = |e: &tungstenite::Error| matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));
                'session: while !stopping.load(Ordering::Relaxed) {
                    match client.read() {
                        Ok(m @ tungstenite::Message::Text(_)) => { if server.send(m).is_err() { break 'session; } }
                        Ok(tungstenite::Message::Close(_)) => break 'session,
                        Ok(_) => {}
                        Err(e) if timed_out(&e) => {}
                        Err(_) => break 'session,
                    }
                    match server.read() {
                        Ok(tungstenite::Message::Text(t)) => {
                            let mut frame: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
                            if frame["ev"] == "status" {
                                rewrite(&mut frame);
                                count.fetch_add(1, Ordering::Relaxed);
                            }
                            if client.send(tungstenite::Message::text(frame.to_string())).is_err() { break 'session; }
                        }
                        Ok(tungstenite::Message::Close(_)) => break 'session,
                        Ok(_) => {}
                        Err(e) if timed_out(&e) => {}
                        Err(_) => break 'session,
                    }
                }
                let _ = client.close(None);
                let _ = server.close(None);
            }
        });
        Ok(Self { url: format!("ws://127.0.0.1:{port}/ws"), port, rewritten, stop })
    }
    /// End the proxy; how many `status` replies it rewrote.
    fn stop(self) -> usize {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.rewritten.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Unix milliseconds now.
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The ANSI keyboard's key code for a character GPUI reads back from `keyCode`.
fn keycode(ch: char) -> u16 {
    match ch {
        'a' => 0, 's' => 1, 'd' => 2, 'f' => 3, 'h' => 4, 'g' => 5, 'z' => 6, 'x' => 7, 'c' => 8, 'v' => 9, 'b' => 11, 'q' => 12, 'w' => 13, 'e' => 14,
        'r' => 15, 'y' => 16, 't' => 17, '1' => 18, '2' => 19, '3' => 20, '4' => 21, '6' => 22, '5' => 23, '=' => 24, '9' => 25, '7' => 26, '-' => 27,
        '8' => 28, '0' => 29, ']' => 30, 'o' => 31, 'u' => 32, '[' => 33, 'i' => 34, 'p' => 35, 'l' => 37, 'j' => 38, '\'' => 39, 'k' => 40, ';' => 41,
        '\\' => 42, ',' => 43, '/' => 44, 'n' => 45, 'm' => 46, '.' => 47, ' ' => 49, '_' => 27, ':' => 41, upper if upper.is_ascii_uppercase() => keycode(upper.to_ascii_lowercase()), other => panic!("no key code for {other:?}: add it to keycode()"),
    }
}

fn main() -> Result<()> {
    let output = PathBuf::from(std::env::var("WHEEL_CLIENT_RESULTS")?);
    let settings_only = std::env::args().any(|arg| arg == "--settings-only");
    std::fs::create_dir_all(&output)?;
    let passed = std::sync::Arc::new(std::sync::Mutex::new(false));
    let done = passed.clone();
    let pasteboard = wheel_gpui::appkit::clipboard::use_private();
    eprintln!("check: copies and pastes go to the pasteboard {pasteboard}");
    let app = gpui::Application::with_platform(gpui_platform::current_platform(true));
    wheel_gpui::handle_dock(&app);
    app.run(move |cx| {
        // Every check image is one frame: no terminal holds text back for the next.
        wheel_views::terminal::draw_everything(cx);
        wheel_gpui::init(cx);
        cx.spawn(async move |cx| {
            let result = if settings_only {
                check_settings(output.clone(), cx).await
            } else {
                experiment(output.clone(), cx).await
            };
            match result {
                Ok(report) => {
                    std::fs::write(output.join("report.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
                    *done.lock().unwrap() = true;
                    println!("client checks passed");
                }
                Err(error) => {
                    eprintln!("client check failed: {error:#}");
                    // Quitting ends the process with status 0, so a failure leaves with its own.
                    std::process::exit(1);
                }
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    ensure!(*passed.lock().unwrap(), "client check did not pass");
    Ok(())
}

// MARK: Pane drags that leave or stay in a window (wheel-ynjo.8.9)

/// A window as the pane drag steps drive it: its handle, native half, screen frame and id.
#[derive(Clone)]
struct Side {
    h: ClientWindow,
    native: std::rc::Rc<Native>,
    f: Vec<f32>,
    id: String,
}

/// A space of its own in `Side`'s session holding the pane the steps drag.
struct PaneRig {
    space: String,
    pane: String,
    rect: Rect,
    label: String,
    dir: PathBuf,
    /// The space `side` showed before the rig's was selected.
    back: Option<String>,
}

fn away_grid(c: &Client) -> Vec<(String, Rect)> {
    c.layers().first().map(|l| l.leaves.iter().map(|p| (p.leaf.id.clone(), p.rect)).collect()).unwrap_or_default()
}

fn away_holding(c: &Client, pane: &str) -> Option<String> {
    c.layout_lists().1.into_iter().find(|s| s.site_of(pane).is_some()).map(|s| s.id)
}

fn away_lines(h: ClientWindow, cx: &mut AsyncApp) -> Vec<String> {
    h.update(cx, |c, _, _| c.toast_log.iter().filter(|l| l.contains("pane drag") || l.contains("little window")).rev().take(12).cloned().collect()).unwrap_or_default()
}

fn grip_of(r: Rect) -> [f64; 2] {
    [f64::from(r.x + 30.), f64::from(r.y + 11.)]
}

/// Where `to` (screen) is in `from`'s window.
fn local_to(from: &Side, to: (f32, f32)) -> [f64; 2] {
    [f64::from(to.0 - from.f[0]), f64::from(to.1 - from.f[1])]
}

/// A space of its own in `side`'s session with one pane, shown in `side`.
async fn pane_rig_open(side: &Side, pumper: ClientWindow, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<PaneRig> {
    let back = side.h.update(cx, |c, _, _| c.space_id().map(str::to_owned))?;
    let dir = std::env::temp_dir().join(format!("wheel-gpui-pane-rig-{}-{}", std::process::id(), side.id));
    std::fs::create_dir_all(&dir)?;
    let (ok, out, err) = run_pumped(&["space", "new", "--dir", &dir.to_string_lossy(), "--name", "panerig"], connection, layouts, pumper, cx).await?;
    ensure!(ok, "wheel space new for the pane rig failed: {err}");
    let space = out.trim().to_owned();
    let (ok, out, err) = run_pumped(&["space", "move", &space, &side.id], connection, layouts, pumper, cx).await?;
    ensure!(ok, "wheel space move of the pane rig to {} failed: {err} {out}", side.id);
    let mut found = None;
    for _ in 0..50 {
        pump(connection, 100, layouts, pumper, cx).await?;
        side.h.update(cx, |c, _, cx| {
            c.select_space(&space);
            cx.notify();
        })?;
        draw(side.h, None, cx)?;
        found = side.h.update(cx, |c, _, _| (c.space_id() == Some(space.as_str())).then(|| away_grid(c)).and_then(|g| g.first().cloned()))?;
        if found.is_some() {
            break;
        }
    }
    let (pane, rect) = found.ok_or_else(|| anyhow::anyhow!("{} never showed the pane rig's space {space} with a pane", side.id))?;
    let label = side.h.update(cx, |c, _, _| c.layout_lists().1.iter().flat_map(|s| s.shown()).find(|l| l.id == pane).map(|l| c.pane_label(l)))?.unwrap_or_default();
    Ok(PaneRig { space, pane, rect, label, dir, back })
}

/// Close the rig's space when it is still there (a pane that left it may have taken it along).
async fn pane_rig_close(side: &Side, rig: PaneRig, pumper: ClientWindow, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<()> {
    pump(connection, 300, layouts, pumper, cx).await?;
    if side.h.update(cx, |c, _, _| c.layout_lists().1.iter().any(|s| s.id == rig.space)).unwrap_or(false) {
        let (ok, _, err) = run_pumped(&["space", "close", &rig.space], connection, layouts, pumper, cx).await?;
        ensure!(ok, "wheel space close {} after the pane rig failed: {err}", rig.space);
    }
    let _ = std::fs::remove_dir_all(&rig.dir);
    // The window shows what it showed before the rig.
    if let Some(back) = rig.back.filter(|b| *b != rig.space) {
        side.h.update(cx, |c, _, cx| {
            if c.layout_lists().1.iter().any(|s| s.id == back) {
                c.select_space(&back);
            }
            cx.notify();
        })?;
        draw(side.h, None, cx)?;
    }
    Ok(())
}

/// A second space in `side`'s session, so its sidebar and tabs have one it does not show for the
/// pane to be held over; the space's id.
async fn pane_spare_open(side: &Side, pumper: ClientWindow, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<(String, PathBuf)> {
    let dir = std::env::temp_dir().join(format!("wheel-gpui-pane-spare-{}-{}", std::process::id(), side.id));
    std::fs::create_dir_all(&dir)?;
    let (ok, out, err) = run_pumped(&["space", "new", "--dir", &dir.to_string_lossy(), "--name", "panespare"], connection, layouts, pumper, cx).await?;
    ensure!(ok, "wheel space new for the spare space failed: {err}");
    let space = out.trim().to_owned();
    let (ok, out, err) = run_pumped(&["space", "move", &space, &side.id], connection, layouts, pumper, cx).await?;
    ensure!(ok, "wheel space move of the spare space to {} failed: {err} {out}", side.id);
    let mut listed = false;
    for _ in 0..50 {
        pump(connection, 100, layouts, pumper, cx).await?;
        draw(side.h, None, cx)?;
        if side.h.update(cx, |c, _, _| c.session_spaces().iter().any(|s| s.id == space))? {
            listed = true;
            break;
        }
    }
    ensure!(listed, "{} never listed the spare space {space}", side.id);
    Ok((space, dir))
}

/// The first row of `dst`'s sidebar that is not the space it shows.
fn other_row(dst: &Side, cx: &mut AsyncApp) -> Result<(String, [f64; 4])> {
    let rows = dst.h.update(cx, |c, _, _| c.sidebar_json())?;
    rows["rows"].as_array().and_then(|r| r.iter().find(|r| r["active"] == false)).map(|r| (r["id"].as_str().unwrap_or_default().to_owned(), [0, 1, 2, 3].map(|i| r["frame"][i].as_f64().unwrap_or(0.))))
        .ok_or_else(|| anyhow::anyhow!("{}'s sidebar has a row for no space it does not show: {rows}", dst.id))
}

/// Press the rig's pane header in `src`, drag it a little, then onto `target` (screen), and let the
/// windows redraw.
async fn pane_press_and_move(src: &Side, dst: Option<&Side>, rig: &PaneRig, target: (f32, f32), cx: &mut AsyncApp) -> Result<()> {
    let grip = grip_of(rig.rect);
    src.native.call(json!({"op":"post_mouse","kind":"down","point":grip}));
    tick(cx, 100).await;
    src.native.call(json!({"op":"post_mouse","kind":"drag","point":[grip[0] + 20., grip[1] + 20.]}));
    tick(cx, 100).await;
    draw(src.h, None, cx)?;
    src.native.call(json!({"op":"post_mouse","kind":"drag","point":local_to(src, target)}));
    tick(cx, 150).await;
    draw(src.h, None, cx)?;
    if let Some(dst) = dst {
        draw(dst.h, None, cx)?;
    }
    Ok(())
}

/// Hold the pane over `dst`'s row for `held` until `dst` shows that space; the space `dst` showed before.
async fn pane_hold_over_row(src: &Side, dst: &Side, rig: &PaneRig, held: &str, row: [f64; 4], cx: &mut AsyncApp) -> Result<Option<String>> {
    let before = dst.h.update(cx, |c, _, _| c.space_id().map(str::to_owned))?;
    pane_press_and_move(src, Some(dst), rig, (dst.f[0] + row[0] as f32 + 20., dst.f[1] + row[1] as f32 + 5.), cx).await?;
    let aim = src.h.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].clone())?;
    ensure!(aim["away"] == format!("the end of space {held}") && aim["hold"] == json!([dst.id, held]), "the pane drag did not aim at {}'s row for {held}: {aim}; {} logged {:?}", dst.id, src.id, away_lines(src.h, cx));
    let mut switched = false;
    for _ in 0..40 {
        tick(cx, 50).await;
        draw(src.h, None, cx)?;
        draw(dst.h, None, cx)?;
        if dst.h.update(cx, |c, _, _| c.space_id() == Some(held))? {
            switched = true;
            break;
        }
    }
    ensure!(switched, "holding over {}'s row for {held} never showed it there: it shows {:?}; {} logged {:?}", dst.id, shown(dst.h, cx)?, src.id, away_lines(src.h, cx));
    Ok(before)
}

/// Wait for `dst` to show `space` again, redrawing both windows.
async fn pane_wait_shows(src: &Side, dst: &Side, space: Option<&str>, cx: &mut AsyncApp) -> Result<bool> {
    for _ in 0..40 {
        tick(cx, 50).await;
        draw(src.h, None, cx).ok();
        draw(dst.h, None, cx)?;
        if dst.h.update(cx, |c, _, _| c.space_id() == space)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A hold switched a window, then the pane is released over nothing (its own place in the grid):
/// the window shows what it showed before (AppModel.endAway).
async fn pane_hold_then_release(src: &Side, dst: &Side, pumper: ClientWindow, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<Value> {
    let rig = pane_rig_open(src, pumper, connection, layouts, cx).await?;
    let (held, row) = other_row(dst, cx)?;
    let before = pane_hold_over_row(src, dst, &rig, &held, row, cx).await?;
    // Back over its own place: no drop target, no away target.
    src.native.call(json!({"op":"post_mouse","kind":"drag","point":[f64::from(rig.rect.x + rig.rect.w / 2.), f64::from(rig.rect.y + rig.rect.h / 2.)]}));
    tick(cx, 150).await;
    draw(src.h, None, cx)?;
    let aim = src.h.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].clone())?;
    ensure!(aim["away"].is_null() && aim["drop"].is_null() && aim["hold"].is_null(), "the pane over its own place aims at {aim}");
    src.native.call(json!({"op":"post_mouse","kind":"up","point":[f64::from(rig.rect.x + rig.rect.w / 2.), f64::from(rig.rect.y + rig.rect.h / 2.)]}));
    let restored = pane_wait_shows(src, dst, before.as_deref(), cx).await?;
    let (stays, ended) = src.h.update(cx, |c, _, _| (away_holding(c, &rig.pane), c.sidebar_json()["pane_drag"].is_null()))?;
    ensure!(restored && stays.as_deref() == Some(rig.space.as_str()) && ended, "a release over nothing left {} showing {:?}, not {before:?}; the pane is in {stays:?}, drag ended {ended}; {} logged {:?}", dst.id, shown(dst.h, cx)?, src.id, away_lines(src.h, cx));
    let report = json!({"held": held, "switched_to": held, "restored_to": before, "pane_stayed": stays});
    pane_rig_close(src, rig, pumper, connection, layouts, cx).await?;
    Ok(report)
}

/// Escape after a hold with the pointer still: the cancel puts the window back at the next redraw
/// (Client::cancel_pane_drag's restore).
async fn pane_hold_then_escape(src: &Side, dst: &Side, pumper: ClientWindow, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<Value> {
    let rig = pane_rig_open(src, pumper, connection, layouts, cx).await?;
    let (held, row) = other_row(dst, cx)?;
    let before = pane_hold_over_row(src, dst, &rig, &held, row, cx).await?;
    src.native.call(json!({"op":"post_key","text":"\u{1b}","code":53}));
    let restored = pane_wait_shows(src, dst, before.as_deref(), cx).await?;
    let ended = src.h.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].is_null())?;
    ensure!(restored && ended, "Escape after the hold left {} showing {:?}, not {before:?}; drag ended {ended}; {} logged {:?}", dst.id, shown(dst.h, cx)?, src.id, away_lines(src.h, cx));
    src.native.call(json!({"op":"post_mouse","kind":"up","point":local_to(src, (dst.f[0] + row[0] as f32 + 20., dst.f[1] + row[1] as f32 + 5.))}));
    let report = json!({"held": held, "restored_to": before, "drag_ended": ended});
    pane_rig_close(src, rig, pumper, connection, layouts, cx).await?;
    Ok(report)
}

/// The menu bar popover's rows are End targets for a pane, and nothing is held over them.
async fn pane_drag_onto_popover_row(src: &Side, pumper: ClientWindow, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<Value> {
    let rig = pane_rig_open(src, pumper, connection, layouts, cx).await?;
    let menu = app_menu_bar(cx)?;
    cx.update(|cx| menu.update(cx, |m, _| m.press_item()));
    let mut popover = None;
    for _ in 0..50 {
        tick(cx, 100).await;
        popover = menu.update(cx, |m, _| m.popover());
        if popover.is_some() {
            break;
        }
    }
    let popover_any: gpui::AnyWindowHandle = popover.ok_or_else(|| anyhow::anyhow!("the popover did not open for the pane drag"))?.into();
    let mut target = None;
    for _ in 0..30 {
        let _ = popover_any.update(cx, |_, w, cx| w.draw(cx).clear());
        tick(cx, 100).await;
        target = cx.update(|cx| menu.read(cx).drop_popover(cx)).and_then(|p| p.cards.iter().find_map(|c| c.spaces.iter().zip(&c.rows).find(|(s, _)| **s != rig.space).map(|(s, r)| (s.clone(), *r))));
        if target.is_some() {
            break;
        }
    }
    let (space, row) = target.ok_or_else(|| anyhow::anyhow!("the popover never measured a row for a space other than {}", rig.space))?;
    pane_press_and_move(src, None, &rig, (row.x + 20., row.y + 2.), cx).await?;
    let over = src.h.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].clone())?;
    ensure!(over["away"] == format!("the end of space {space}") && over["hold"].is_null() && over["hint"].as_str().is_some_and(|h| h.starts_with(&format!("Move “{}” to the end of “", rig.label))),
        "the pane drag did not aim at the popover's row for {space} at {:?}: {over}; {} logged {:?}", (row.x + 20., row.y + 2.), src.id, away_lines(src.h, cx));
    src.native.call(json!({"op":"post_mouse","kind":"up","point":local_to(src, (row.x + 20., row.y + 2.))}));
    let mut landed = None;
    for _ in 0..50 {
        pump(connection, 100, layouts, pumper, cx).await?;
        landed = src.h.update(cx, |c, _, _| away_holding(c, &rig.pane))?;
        if landed.as_deref() == Some(space.as_str()) {
            break;
        }
    }
    cx.update(|cx| menu.update(cx, |m, cx| m.toggle_popover(None, cx)));
    ensure!(landed.as_deref() == Some(space.as_str()), "the drop on the popover's row for {space} left {} in {landed:?}; {} logged {:?}", rig.pane, src.id, away_lines(src.h, cx));
    let (ok, _, err) = run_pumped(&["pane", "close", &rig.pane], connection, layouts, pumper, cx).await?;
    ensure!(ok, "wheel pane close {} after the popover drop failed: {err}", rig.pane);
    let report = json!({"space": space, "hint": over["hint"], "hold": over["hold"], "landed": landed});
    pane_rig_close(src, rig, pumper, connection, layouts, cx).await?;
    Ok(report)
}

/// A drag inside a little window showing the pane's space docks in that window's own grid
/// (PaneTarget::Home for a little window).
async fn pane_drag_in_little_window(owner: &Side, peer: &Side, pumper: ClientWindow, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<Value> {
    let rig = pane_rig_open(owner, pumper, connection, layouts, cx).await?;
    let (ok, out, err) = run_pumped(&["pane", "split", &rig.pane, "right"], connection, layouts, pumper, cx).await?;
    ensure!(ok, "wheel pane split for the little window failed: {err}");
    let other = out.lines().last().unwrap_or_default().trim().to_owned();
    let mut two = false;
    for _ in 0..50 {
        pump(connection, 100, layouts, pumper, cx).await?;
        draw(owner.h, None, cx)?;
        if owner.h.update(cx, |c, _, _| away_grid(c).len() == 2)? {
            two = true;
            break;
        }
    }
    ensure!(two, "the rig's space never showed two panes after the split");
    owner.h.update(cx, |c, _, cx| {
        c.run_space_menu("little", &rig.space, cx);
        cx.notify();
    })?;
    let little_id = owner.h.update(cx, |c, _, _| c.little_showing(&rig.space))?.ok_or_else(|| anyhow::anyhow!("Open in Little Window opened none"))?;
    let little = cx.update(|_| wheel_gpui::window_handle(&little_id)).ok_or_else(|| anyhow::anyhow!("little window {little_id} has no handle"))?;
    let mut grid = vec![];
    for _ in 0..50 {
        pump(connection, 100, layouts, pumper, cx).await?;
        draw(little, None, cx)?;
        grid = little.update(cx, |c, _, _| away_grid(c))?;
        if grid.len() == 2 {
            break;
        }
    }
    ensure!(grid.len() == 2, "the little window drew {grid:?}, not the two panes of {}", rig.space);
    let native = little.update(cx, |c, _, _| c.native())?;
    let frame_now = |n: &Native| -> Vec<f32> { wheel_gpui::appkit::window::frame(n.ns_view()).map(|p| p.frame.iter().map(|v| *v as f32).collect()).unwrap_or_default() };
    // Beside both main windows: windows that are never on screen have no stacking order, so the
    // pointer must be over the little window alone for it to be the one under it.
    let beside = (owner.f[0] + owner.f[2]).max(peer.f[0] + peer.f[2]) + 40.;
    wheel_gpui::appkit::window::move_to(native.ns_view(), [f64::from(beside), f64::from(owner.f[1])]);
    let mut frame = vec![];
    for _ in 0..30 {
        draw(little, None, cx)?;
        tick(cx, 100).await;
        frame = frame_now(&native);
        if frame.len() == 4 && (frame[0] - beside).abs() < 2. {
            break;
        }
    }
    ensure!(frame.len() == 4 && (frame[0] - beside).abs() < 2., "the little window {little_id} is at {frame:?}, not moved to x {beside}");
    let (moved, moved_rect) = grid.iter().find(|(id, _)| *id == rig.pane).cloned().unwrap();
    let (target, target_rect) = grid.iter().find(|(id, _)| *id == other).cloned().ok_or_else(|| anyhow::anyhow!("the little window shows no pane {other}: {grid:?}"))?;
    // The moved pane goes on the target's side farther from it, whichever that is.
    let side = if moved_rect.x < target_rect.x { wheel_proto::Dir::Right } else { wheel_proto::Dir::Left };
    let on = if side == wheel_proto::Dir::Right { (target_rect.x + target_rect.w - 8., target_rect.y + target_rect.h / 2.) } else { (target_rect.x + 8., target_rect.y + target_rect.h / 2.) };
    let grip = grip_of(moved_rect);
    native.call(json!({"op":"post_mouse","kind":"down","point":grip}));
    tick(cx, 100).await;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[grip[0] + 20., grip[1] + 20.]}));
    tick(cx, 100).await;
    draw(little, None, cx)?;
    native.call(json!({"op":"post_mouse","kind":"drag","point":[f64::from(on.0), f64::from(on.1)]}));
    tick(cx, 150).await;
    draw(little, None, cx)?;
    let aim = little.update(cx, |c, _, _| c.sidebar_json()["pane_drag"].clone())?;
    let zone = wheel_gpui::grid_drop::Zone::Edge(side).label();
    ensure!(aim["away"].is_null() && aim["drop"] == json!({"target": target, "zone": zone}), "the drag inside the little window {little_id} at {on:?} aims at {aim}, not the {zone} of {target}; little frame {frame:?}, windows {:?} and {:?}", owner.f, peer.f);
    native.call(json!({"op":"post_mouse","kind":"up","point":[f64::from(on.0), f64::from(on.1)]}));
    let mut docked = false;
    for _ in 0..50 {
        pump(connection, 100, layouts, pumper, cx).await?;
        draw(little, None, cx)?;
        let now = little.update(cx, |c, _, _| away_grid(c))?;
        let (m, t) = (now.iter().find(|(id, _)| *id == moved), now.iter().find(|(id, _)| *id == target));
        if m.zip(t).is_some_and(|(m, t)| if side == wheel_proto::Dir::Right { m.1.x > t.1.x } else { m.1.x < t.1.x }) {
            docked = true;
            break;
        }
    }
    ensure!(docked, "the drop in the little window did not dock {moved} on the {zone} of {target}: {:?}", little.update(cx, |c, _, _| away_grid(c))?);
    little.update(cx, |c, _, _| c.little_back())?;
    for _ in 0..30 {
        draw(little, None, cx).ok();
        tick(cx, 100).await;
        if cx.update(|_| wheel_gpui::window_handle(&little_id)).is_none() {
            break;
        }
    }
    let report = json!({"pane": moved, "target": target, "zone": zone, "docked": docked, "little": little_id});
    pane_rig_close(owner, rig, pumper, connection, layouts, cx).await?;
    Ok(report)
}

/// The source window closing in the middle of a pane drag puts the windows a hold switched back
/// (wheel-ynjo.8.8): `src` drags over `dst`'s row until `dst` shows that space, then `src` closes.
async fn pane_drag_source_closes(src: &Side, dst: &Side, pumper: ClientWindow, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<Value> {
    let rig = pane_rig_open(src, pumper, connection, layouts, cx).await?;
    let (held, row) = other_row(dst, cx)?;
    let before = pane_hold_over_row(src, dst, &rig, &held, row, cx).await?;
    src.h.update(cx, |_, w, _| w.remove_window())?;
    let restored = pane_wait_shows(src, dst, before.as_deref(), cx).await?;
    ensure!(restored, "{} closed in the middle of the drag and {} still shows {:?}, not {before:?}", src.id, dst.id, shown(dst.h, cx)?);
    let (ok, _, err) = run_pumped(&["space", "close", &rig.space], connection, layouts, pumper, cx).await?;
    ensure!(ok, "wheel space close {} after the source closed failed: {err}", rig.space);
    let _ = std::fs::remove_dir_all(&rig.dir);
    Ok(json!({"held": held, "restored_to": before, "closed": src.id}))
}

/// The pane drag cases wheel-ynjo.8.9 adds, in one place; the last closes the second window.
async fn pane_drag_cases(first: &Side, second: &Side, connection: &mut Connection, layouts: &mut usize, cx: &mut AsyncApp) -> Result<Value> {
    let pumper = first.h;
    let spare_first = pane_spare_open(first, pumper, connection, layouts, cx).await?;
    let spare_second = pane_spare_open(second, pumper, connection, layouts, cx).await?;
    let restore = pane_hold_then_release(first, second, pumper, connection, layouts, cx).await?;
    let escape = pane_hold_then_escape(first, second, pumper, connection, layouts, cx).await?;
    let popover = pane_drag_onto_popover_row(first, pumper, connection, layouts, cx).await?;
    let little = pane_drag_in_little_window(first, second, pumper, connection, layouts, cx).await?;
    let closes = pane_drag_source_closes(second, first, pumper, connection, layouts, cx).await?;
    for (space, dir) in [spare_first, spare_second] {
        // The spare may be gone with the window that held it.
        let _ = run_pumped(&["space", "close", &space], connection, layouts, pumper, cx).await?;
        let _ = std::fs::remove_dir_all(dir);
    }
    Ok(json!({"restore_after_drop": restore, "escape_after_hold": escape, "popover_row": popover, "little_home": little, "source_closes": closes}))
}
