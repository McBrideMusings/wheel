//! The debug server's routes (DebugServer.swift), run on the GPUI thread against the window:
//! `GET /state` reads the client as JSON, `POST /window/snapshot?path=` draws the window to a
//! PNG, and the rest drive the client's own code paths, so a check exercises what the buttons,
//! keys and cards do, never a private shortcut. Each POST answers with the state as it was once
//! the request ran and before wheeld answered, as the Swift server does. The transport is
//! `crate::debug`.
use super::*;
use crate::debug::{Request, error};
use serde_json::{Value, json};

/// What a request came to: an answer, a snapshot the caller draws once the view is free
/// (drawing re-enters the view, which cannot happen while it is being updated), or keystrokes the
/// caller sends through the window as a real key goes, so they reach whatever holds the keyboard
/// (the composer's input among them), or a script run in a page, whose result the caller waits on.
pub enum Answer {
    Done(String, Value),
    /// The path to save to, and whether to draw the Settings window in place of this one.
    Snapshot(String, bool),
    Keys(Vec<gpui::Keystroke>),
    Eval(u64, futures::channel::oneshot::Receiver<Result<String, String>>),
    /// A left click the caller sends through the window's views at a point from the window's top
    /// left, once the view is free (GPUI's own handlers update it), and the pane under that point.
    Click(Rc<Native>, Option<String>, (f32, f32), Option<String>, i64),
}

fn ok(body: Value) -> Answer {
    Answer::Done("200 OK".to_owned(), body)
}
fn refuse(status: &str, why: &str) -> Answer {
    Answer::Done(status.to_owned(), error(why))
}
/// The keystrokes typing `text` delivers: GPUI names the space bar `space`.
fn typing(text: &str) -> Vec<gpui::Keystroke> {
    text.chars().map(|ch| {
        let key = if ch == ' ' { "space".to_owned() } else { ch.to_lowercase().to_string() };
        gpui::Keystroke { modifiers: gpui::Modifiers::default(), key, key_char: Some(ch.to_string()) }
    }).collect()
}
const BAD: &str = "400 Bad Request";
const MISSING: &str = "404 Not Found";

impl Client {
    /// Deliver a left click at `click`, then `keys`, in one update of the window, so no frame is
    /// drawn between them: a key that arrives before the next refresh of a visible window.
    fn type_before_a_frame(&mut self, click: Option<(f32, f32)>, keys: Vec<gpui::Keystroke>, cx: &mut Context<Self>) {
        let Some(window) = crate::window_handle(&self.window_id) else { return };
        cx.defer(move |cx| {
            let any: gpui::AnyWindowHandle = window.into();
            let _ = any.update(cx, |_, window, cx| {
                if let Some((x, y)) = click {
                    let position = gpui::point(gpui::px(x), gpui::px(y));
                    let down = gpui::MouseDownEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() };
                    let up = gpui::MouseUpEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() };
                    window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
                    window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
                }
                for k in keys {
                    window.dispatch_keystroke(k, cx);
                }
            });
            let _ = window.update(cx, |client, _, _| client.key_down = None);
        });
    }

    /// Answer one request. `window` is the window the request reached, for a snapshot.
    pub fn debug_request(&mut self, request: &Request, cx: &mut Context<Self>) -> Answer {
        let q = |name: &str| request.query.get(name).cloned();
        let path = request.path.as_str();
        // Reads are not logged: a check polls `/state` and the log is what it reads.
        if request.method != "GET" {
            // A typed push URL's user:password stays out of the log.
            let mut query: Vec<String> = request.query.iter().map(|(k, v)| format!("{k}={}", crate::settings::without_credentials(v))).collect();
            query.sort();
            let separator = if query.is_empty() { "" } else { "?" };
            self.log(format!("debug: {} {path}{separator}{}", request.method, query.join("&")));
        }
        if self.hidden && matches!(path, "/window/front" | "/window/back" | "/app/activate" | "/input/mouse" | "/input/key") {
            return refuse("403 Forbidden", "this app is hidden for a check and never takes focus or input; use the debug routes (/key, /action, /pane/*, /procs), or run it without WHEEL_HIDDEN to watch");
        }
        if request.method == "GET" {
            return match path {
                "/state" => ok(self.state_json()),
                "/geometry" => ok(self.geometry_json()),
                "/metrics" => self.metrics_answer(None),
                _ => refuse(MISSING, "no such route"),
            };
        }
        if request.method != "POST" {
            return refuse("405 Method Not Allowed", "GET or POST");
        }
        let answer = match path {
            "/metrics" => return self.metrics_answer(q("action").as_deref()),
            "/window/snapshot" => {
                let Some(target) = q("path") else { return refuse(BAD, "path is required") };
                return Answer::Snapshot(target, q("of").as_deref() == Some("settings"));
            }
            // Body `{"pane": "p3", "js": "…"}`: the script's result in the pane's page, as `{"result": …}`.
            "/web/eval" => {
                let body: Value = serde_json::from_str(&request.body).unwrap_or_default();
                let (Some(pane), Some(js)) = (body["pane"].as_str(), body["js"].as_str()) else { return refuse(BAD, "the body is {\"pane\": <id>, \"js\": <script>}") };
                self.open_waiting_view(pane);
                // A plugin page's web embed answers under its key, `<pane>#<node>`.
                if !self.opened.get(pane).is_some_and(|kind| kind.starts_with("web:") || kind == "browser") && !self.embed_slots.contains_key(pane) {
                    return refuse(MISSING, &format!("pane {pane} shows no artifact page or web page"));
                }
                self.log(format!("debug: web eval on {pane}"));
                let (id, result) = self.eval_for_debug(pane, js);
                return Answer::Eval(id, result);
            }
            // Count the pane's page visible for `seconds`, so a hidden app's page runs as one on screen.
            "/web/hold" => {
                let (Some(pane), Some(seconds)) = (q("pane"), q("seconds").and_then(|s| s.parse::<f64>().ok())) else { return refuse(BAD, "pane=<id> and seconds=<n> are required") };
                self.open_waiting_view(&pane);
                if !self.native.hold(&pane, seconds) {
                    return refuse(MISSING, &format!("pane {pane} has no web view"));
                }
                self.log(format!("debug: web hold on {pane} for {seconds} s"));
                return ok(serde_json::json!({}));
            }
            "/key" => {
                let Some(keys) = q("keys") else { return refuse(BAD, "keys=<chord> is required") };
                let Some(chord) = crate::keymap::KeyChord::parse(&keys) else { return refuse(BAD, "keys must be a chord such as shift+cmd+d or escape") };
                return Answer::Keys(vec![chord.keystroke()]);
            }
            "/type" => {
                let Some(text) = q("text") else { return refuse(BAD, "text= is required") };
                // `focus=<pane>` or `confirm=no` happens first, and the keys follow before a frame is drawn.
                let (focus, no) = (q("focus"), q("confirm").as_deref() == Some("no"));
                if focus.is_none() && !no {
                    return Answer::Keys(typing(&text));
                }
                if let Some(pane) = focus {
                    self.focus_pane(&pane);
                }
                if no {
                    self.answer_confirmation(false);
                }
                cx.notify();
                self.type_before_a_frame(None, typing(&text), cx);
                None
            }
            "/action" => {
                let Some(id) = q("id") else { return refuse(BAD, "id= is required") };
                if !self.all_actions().iter().any(|a| a.id == id) {
                    return refuse(MISSING, "no action with that id");
                }
                self.run_action(&id, cx);
                None
            }
            "/confirm" => {
                if self.confirmation.is_none() {
                    return refuse(MISSING, "no confirmation is open");
                }
                match q("answer").as_deref() {
                    Some("yes") => self.answer_confirmation(true),
                    Some("no") => self.answer_confirmation(false),
                    Some("save") if self.confirmation.as_ref().is_some_and(|c| !c.save.is_empty()) => self.answer_confirmation_save(cx),
                    _ => return refuse(BAD, "answer must be yes or no, or save when the question offers Save"),
                }
                None
            }
            // One native op, its JSON as the body, answered with the pane host's reply.
            "/native" => {
                let Ok(op) = serde_json::from_str::<Value>(&request.body) else { return refuse(BAD, "the body must be a JSON native op") };
                return ok(self.native.call(op));
            }
            // A file on this Mac attached to the agent's next message, as a drop attaches it.
            "/agent/attach" => {
                let (Some(agent), Some(file)) = (q("agent"), q("path")) else { return refuse(BAD, "agent= and path= are required") };
                self.attach_paths(&agent, &[std::path::PathBuf::from(file)], cx);
                None
            }
            "/agent" | "/agent/draft" | "/agent/focus" => {
                let Some(agent) = q("agent") else { return refuse(BAD, "agent=<name> is required") };
                let Some(pane) = self.spaces.shown_agent(&agent).map(|l| l.id.clone()) else {
                    return refuse(MISSING, "no agent pane shows that agent");
                };
                match path {
                    "/agent" => {
                        self.set_draft(&agent, String::new());
                        self.send(&ClientMsg::AgentSend { req: None, agent: agent.clone(), text: request.body.clone() });
                    }
                    "/agent/draft" => {
                        self.set_draft(&agent, request.body.clone());
                    }
                    _ => self.focus_pane(&pane),
                }
                None
            }
            "/perm" => {
                let (Some(id), Some(choice)) = (q("id"), q("choice")) else { return refuse(BAD, "id= and choice= are required") };
                if !self.perms.iter().any(|p| p.id == id) {
                    return refuse(MISSING, "no waiting permission with that id");
                }
                self.log(format!("debug: answer {id} {choice}"));
                self.send(&ClientMsg::PermAnswer { req: None, id, choice });
                None
            }
            "/procs" => {
                let Some(space) = q("space").or_else(|| self.space_id.clone()) else { return refuse(BAD, "space=<id> is required") };
                let pid = q("pid").and_then(|p| p.parse::<u32>().ok());
                match q("action").as_deref().unwrap_or("list") {
                    "list" => self.request_procs(&space),
                    "open" => self.open_processes(&space),
                    "close" => self.close_processes(),
                    "choose" => {
                        let Some(pid) = pid else { return refuse(BAD, "pid=<n> is required") };
                        self.procs.toggle_chosen(pid);
                    }
                    "filter" => self.procs.filter = q("text").unwrap_or_default(),
                    "stop" => {
                        let Some(pid) = pid else { return refuse(BAD, "pid=<n> is required") };
                        self.stop_proc(&space, pid, q("force").as_deref() == Some("true"));
                    }
                    _ => return refuse(BAD, "action must be list, open, close, choose, filter or stop"),
                }
                None
            }
            "/focus" => {
                if let Some(space) = q("space") {
                    self.show_space_anywhere(&space);
                } else if let Some(pane) = q("pane") {
                    self.show_pane(&pane);
                } else {
                    return refuse(BAD, "space= or pane= is required");
                }
                None
            }
            "/space" => {
                let Some(cwd) = q("cwd") else { return refuse(BAD, "cwd=<dir> is required") };
                self.create_space(&cwd);
                None
            }
            "/space/close" => {
                let Some(id) = q("id") else { return refuse(BAD, "id= is required") };
                self.ask_close_space(&id);
                None
            }
            "/split" => {
                let (Some(pane), Some(dir)) = (q("pane"), q("dir")) else { return refuse(BAD, "pane= and dir=left|right|up|down are required") };
                let dir = match dir.as_str() {
                    "left" => wheel_proto::Dir::Left,
                    "right" => wheel_proto::Dir::Right,
                    "up" => wheel_proto::Dir::Up,
                    "down" => wheel_proto::Dir::Down,
                    _ => return refuse(BAD, "dir must be left, right, up or down"),
                };
                self.send_layout(|req| ClientMsg::PaneSplit { req: Some(req), pane, dir: Some(dir), focus: false, site: None });
                None
            }
            "/kind" => {
                let (Some(pane), Some(kind)) = (q("pane"), q("kind")) else { return refuse(BAD, "pane= and kind=empty|terminal|web|browser are required") };
                let kind = match kind.as_str() {
                    "empty" => NewPaneKind::Empty,
                    "terminal" => NewPaneKind::Terminal,
                    "web" => NewPaneKind::Web,
                    "browser" => NewPaneKind::Browser,
                    "plugin" => NewPaneKind::Plugin,
                    _ => return refuse(BAD, "kind must be empty, terminal, web, browser or plugin"),
                };
                let artifact = q("artifact");
                let scope = match q("scope").as_deref() {
                    None => None,
                    Some("project") => Some(wheel_proto::ArtifactScope::Project),
                    Some("machine") => Some(wheel_proto::ArtifactScope::Machine),
                    Some(_) => return refuse(BAD, "scope must be project or machine"),
                };
                self.send_layout(|req| ClientMsg::PaneSetKind { files: None, home: None, req: Some(req), pane, kind, artifact, scope, url: None, plugin: q("plugin").zip(q("plugin_pane")).map(|(plugin, pane)| wheel_proto::PluginPaneRef { plugin, pane }) });
                None
            }
            // A plugin pane's drawn view and script state (`Client::plugin_op`): `action=state`, `press&component=<id>`, `set&component=<id>&value=<text>`
            // (or `json=<JSON value>` for a CheckBox, ChoicePicker, ...), `raise&component=<id>&key=<rowAction|hits.0.action>&context=<JSON object>`,
            // `hover&component=<id>` (a pointer held on it; no component takes it away), `menu&component=<id>` (opens its
            // `contextMenu`, listed in the state's `menu`), `menu_pick&value=<index>` (picks that item of the open menu).
            "/plugin" => {
                let (Some(pane), Some(action)) = (q("pane"), q("action")) else { return refuse(BAD, "pane= and action=state|press|set|raise|hover|menu|menu_pick are required") };
                let parse = |name: &str| q(name).map(|t| serde_json::from_str::<Value>(&t)).transpose();
                let (Ok(json_value), Ok(context)) = (parse("json"), parse("context")) else { return refuse(BAD, "json= and context= must be JSON") };
                let value = json_value.or_else(|| q("value").map(Value::String));
                Some(self.plugin_op(&pane, &json!({"action":action,"component":q("component"),"value":value,"key":q("key"),"context":context}), cx))
            }
            // Presses the plugin pane row of an empty pane's picker (`pane=<id>&plugin=<id>&plugin_pane=<id>`) through the row's own press,
            // so it exists only while the pane is empty and the shown space's `plugin_ls` lists that plugin pane.
            // A click on the built-in footer's item: `pane`, `item` (its id, `directory` or `branch`).
            "/footer/press" => {
                let (Some(pane), Some(item)) = (q("pane"), q("item")) else { return refuse(BAD, "pane= and item= are required") };
                if !self.press_footer_item(&pane, &item, cx) {
                    return refuse(MISSING, "the footer has no such item to press");
                }
                None
            }
            // A click on the bottom row's item `item` (its id).
            "/strip/press" => {
                let Some(item) = q("item") else { return refuse(BAD, "item= is required") };
                if !self.press_strip_item(&item, cx) {
                    return refuse(MISSING, "the bottom row has no such item to press");
                }
                None
            }
            "/empty/plugin" => {
                let (Some(pane), Some(plugin), Some(plugin_pane)) = (q("pane"), q("plugin"), q("plugin_pane")) else { return refuse(BAD, "pane=, plugin= and plugin_pane= are required") };
                if !self.spaces.shown_pane(&pane).is_some_and(|l| l.kind == "empty") {
                    return refuse(MISSING, "no empty pane with that id in the shown spaces");
                }
                let offered = self.plugin_packages.get(&self.picker_dir(&pane)).is_some_and(|list| list.iter().any(|p| p.id == plugin && p.panes.iter().any(|x| x.id == plugin_pane)));
                if !offered {
                    return refuse(MISSING, "the shown space offers no such plugin pane button");
                }
                self.show_plugin(&pane, &plugin, &plugin_pane);
                None
            }
            // Scrolls a plugin pane's view or an agent pane's transcript with no pointer: `dy=<points>` (positive is down) or
            // `to=top|bottom`; a plugin pane answers its `fills` and `scroll` offsets; an agent pane's shows in `/state` `panes.<p>.scroll`.
            "/pane/scroll" => {
                let Some(pane) = q("pane") else { return refuse(BAD, "pane= and dy=<points> or to=top|bottom are required") };
                let dy = q("dy").map(|d| d.parse::<f64>());
                if !matches!(dy, None | Some(Ok(_))) || matches!(dy, Some(Ok(d)) if !d.is_finite()) { return refuse(BAD, "dy= must be a number") }
                if dy.is_none() && !matches!(q("to").as_deref(), Some("top" | "bottom")) { return refuse(BAD, "pane= and dy=<points> or to=top|bottom are required") }
                if let Some(agent) = self.spaces.shown_pane(&pane).and_then(|l| l.agent.clone()) {
                    if !self.scroll_column(&agent, dy.and_then(Result::ok), q("to").as_deref()) { return refuse(MISSING, "that agent pane's transcript has not been laid out") }
                    cx.notify();
                    None
                } else {
                    Some(self.plugin_op(&pane, &json!({"action":"scroll","dy":dy.and_then(Result::ok),"to":q("to")}), cx))
                }
            }
            "/start" => {
                let (Some(pane), Some(kind)) = (q("pane"), q("kind")) else { return refuse(BAD, "pane= and kind=terminal|agent are required") };
                match kind.as_str() {
                    "terminal" => self.send_layout(|req| ClientMsg::PaneSetKind { files: None, home: None, req: Some(req), pane, kind: NewPaneKind::Terminal, artifact: None, scope: None, url: None, plugin: None }),
                    "agent" => {
                        let Some(agent) = q("agent") else { return refuse(BAD, "agent=<name> is required") };
                        self.send(&ClientMsg::PaneStart { req: None, pane, kind: wheel_proto::StartKind::Agent, message: q("message"), agent: Some(agent), model: None, permission_mode: None, sandbox: None, dir: None });
                    }
                    _ => return refuse(BAD, "kind must be terminal or agent"),
                }
                None
            }
            "/term/type" => {
                let (Some(pane), Some(text)) = (q("pane"), q("text")) else { return refuse(BAD, "pane= and text= are required") };
                if !self.term_type(&pane, &text) {
                    return refuse(MISSING, "no terminal pane with that id is drawn");
                }
                None
            }
            // What a drop of these files does, for the check: the drag itself needs a real pointer.
            "/term/drop" => {
                let Some(pane) = q("pane") else { return refuse(BAD, "pane= is required") };
                let Ok(paths) = serde_json::from_str::<Vec<std::path::PathBuf>>(&request.body) else { return refuse(BAD, "the body must be a JSON array of paths") };
                return ok(json!({"dropped": self.term_drop(&pane, &paths)}));
            }
            // The check's stand-in for a window edge held (on=true), let go (on=false) or handed back to AppKit (no on).
            "/live_resize" => {
                let set = match q("on").as_deref() {
                    Some("true") => Some(true),
                    Some("false") => Some(false),
                    None => None,
                    _ => return refuse(BAD, "on must be true or false"),
                };
                crate::appkit::live_resize::stand_in(set, cx);
                // The global's observer reaches this window after the answer; the answer says the hold now.
                self.set_live_resize(set.unwrap_or(false));
                return ok(json!({"held": self.terms.hold.held()}));
            }
            "/ratio" => {
                let (Some(split), Some(ratio)) = (q("split"), q("ratio").and_then(|r| r.parse::<f64>().ok())) else { return refuse(BAD, "split= and ratio=<0..1> are required") };
                self.send(&ClientMsg::SplitRatio { req: None, split, ratio });
                None
            }
            // A real click (an NSEvent pair through the window's views) at the middle of `pane`'s
            // body or header (`at=body|header`), or at `x`,`y`; answers with the pane under it.
            "/pane/click" => {
                let number = |name: &str| q(name).and_then(|v| v.parse::<f32>().ok());
                let point = match (number("x"), number("y")) {
                    (Some(x), Some(y)) => (x, y),
                    _ => {
                        let Some(pane) = q("pane") else { return refuse(BAD, "pane=<id> (with at=body|header) or x= and y= is required") };
                        let Some(r) = self.scene().0.into_iter().find(|p| p.leaf.id == pane).map(|p| p.rect) else { return refuse(MISSING, "that pane is not drawn in this window") };
                        match q("at").as_deref() {
                            None | Some("body") => (r.x + r.w / 2., r.y + TITLE + (r.h - TITLE) / 2.),
                            Some("header") => (r.x + r.w / 2., r.y + TITLE / 2.),
                            Some(_) => return refuse(BAD, "at is body or header"),
                        }
                    }
                };
                // `kind=down|drag|move|up` posts that one event instead of a click; `clicks=2` makes it a double click.
                let kind = q("kind");
                if kind.as_deref().is_some_and(|k| !matches!(k, "down" | "drag" | "move" | "up")) {
                    return refuse(BAD, "kind is down, drag, move or up");
                }
                let under = self.pane_under(point.0, point.1);
                // `then=<text>` is a click through GPUI and the keys right behind it, with no frame between.
                if let Some(text) = q("then") {
                    self.type_before_a_frame(Some(point), typing(&text), cx);
                    return ok(serde_json::json!({"pane": under}));
                }
                self.log(format!("pane {} {} at {},{}", kind.as_deref().unwrap_or("click"), under.as_deref().unwrap_or("nothing"), point.0, point.1));
                let clicks = q("clicks").and_then(|c| c.parse::<i64>().ok()).unwrap_or(1);
                return Answer::Click(self.native(), under, point, kind, clicks);
            }
            "/link" => {
                let (Some(agent), Some(label)) = (q("agent"), q("label")) else { return refuse(BAD, "agent=, label= and do=hover|click|reveal|open|menu are required") };
                let found = self.drawn.borrow().iter().filter(|d| d.agent == agent).find_map(|d| {
                    let (range, address) = d.links.iter().find(|(r, _)| d.text[r.clone()] == label)?;
                    Some(super::links::Hover { agent: d.agent.clone(), row: d.row, block: d.block, range: range.clone(), address: address.clone() })
                });
                let Some(hover) = found else { return refuse(MISSING, "no drawn link of that agent has that label") };
                let keys = q("keys").unwrap_or_default();
                let held = crate::chat_links::Held { command: keys.contains("command"), shift: keys.contains("shift"), option: keys.contains("option"), control: keys.contains("control") };
                match q("do").as_deref() {
                    Some("hover") => {
                        self.links.hover = Some(hover);
                        self.invalidate_bodies(cx);
                        cx.notify();
                    }
                    Some("click") => self.open_link(&agent, &hover.address, held, cx),
                    Some(action @ ("reveal" | "open")) => self.file_card_action(&agent, &hover.address, action == "reveal", cx),
                    // The link's menu, as a right-click opens it; `item=` then runs that row.
                    Some("menu") => {
                        if !self.open_link_menu(&agent, &hover.address, 10., 10.) {
                            return refuse(MISSING, "that link has no menu");
                        }
                        if let Some(item) = q("item")
                            && !self.run_link_action(&item, cx)
                        {
                            return refuse(MISSING, "the link menu has no such item");
                        }
                        cx.notify();
                    }
                    _ => return refuse(BAD, "do is hover, click, reveal, open or menu (with item=)"),
                }
                None
            }
            "/pane/close" | "/pane/focused" => {
                let Some(pane) = q("pane") else { return refuse(BAD, "pane= is required") };
                if path == "/pane/close" { self.ask_close_pane(&pane) } else { self.jump_to(&pane) }
                None
            }
            // What the menu bar's Stop Server and Start Server do, and the notice's Restart Server.
            "/server" => {
                match q("action").as_deref() {
                    Some("stop") => super::server::stop(self.spaces.len()),
                    Some("start") => super::server::start(),
                    Some("restart") => self.restart_server(),
                    _ => return refuse(BAD, "action=stop|start|restart"),
                }
                None
            }
            "/settings" => {
                match q("action").as_deref() {
                    Some("open") => self.open_settings(),
                    Some("close") => self.close_settings(),
                    Some("tab") => {
                        let Some(tab) = q("tab").and_then(|t| crate::settings::Tab::named(&t)) else { return refuse(BAD, "tab= must name a Settings tab") };
                        self.settings_tab(tab);
                    }
                    // `do=ls|save|use|rm&area=terminal|chat&name=`, as the preset rows' presses.
                    Some("preset") => {
                        let Some(action) = q("do").and_then(|a| serde_json::from_value(json!(a)).ok()) else { return refuse(BAD, "do=ls|save|use|rm") };
                        let area = q("area").and_then(|a| serde_json::from_value(json!(a)).ok());
                        self.preset_action(action, area, q("name").unwrap_or_default());
                    }
                    Some("project") => {
                        let Some(id) = q("id") else { return refuse(BAD, "id= is required") };
                        self.select_settings_project(&id);
                    }
                    // The tailnet line's switch (`on=1|0`). `show=` draws a state no check can reach
                    // without a tailnet login, until wheeld next reports the node.
                    Some("tailnet") => match (q("on").as_deref(), q("show")) {
                        (Some(on @ ("1" | "0")), None) => self.set_tailnet(on == "1"),
                        (None, Some(show)) => {
                            let Ok(state) = serde_json::from_value(json!(show)) else { return refuse(BAD, "show= is a tailnet state") };
                            self.settings.devices.tailnet = wheel_proto::TailnetInfo { state, url: q("url"), login_url: q("login"), problem: q("problem") };
                        }
                        _ => return refuse(BAD, "on=1|0 or show=<state>"),
                    },
                    Some("allow") => {
                        let Some(id) = q("id") else { return refuse(BAD, "id= is required") };
                        self.allow_device(&id);
                    }
                    // Draws Folder access as when macOS granted the server a folder after it
                    // started and the running server still cannot open it, a state this Mac's
                    // TCC never holds. It lasts until the next status reply or grant look.
                    Some("folders") if q("state").as_deref() == Some("granted-after-start") => {
                        let Some(started) = self.server_started else { return refuse(MISSING, "the server has not said when it started") };
                        let Some(host) = self.settings.host.as_mut() else { return refuse(MISSING, "Settings has no host yet") };
                        for folder in &mut host.folders {
                            folder.allowed = false;
                            folder.waiting = false;
                        }
                        self.grant_since_start = Some(started);
                    }
                    Some("scroll") if !self.settings_open => match (q("to").as_deref(), q("y").map(|y| y.parse::<f32>())) {
                        (Some("bottom"), None) => self.settings_pane_scroll.scroll_to_bottom(),
                        (Some("top"), None) => self.settings_pane_scroll.set_offset(gpui::Point::default()),
                        (None, Some(Ok(y))) if y >= 0. => self.settings_pane_scroll.set_offset(gpui::point(px(0.), px(-y))),
                        _ => return refuse(BAD, "give to=top|bottom or y=<points from the top>"),
                    },
                    Some("scroll") => match (q("to").as_deref(), q("y").map(|y| y.parse::<f32>())) {
                        (Some("bottom"), None) => self.settings_scroll.scroll_to_bottom(),
                        (Some("top"), None) => self.settings_scroll.set_offset(gpui::Point::default()),
                        // GPUI's offset is negative as the page moves up.
                        (None, Some(Ok(y))) if y >= 0. => self.settings_scroll.set_offset(gpui::point(px(0.), px(-y))),
                        _ => return refuse(BAD, "give to=top|bottom or y=<points from the top>"),
                    },
                    Some("speech") => {
                        use crate::speech::Cmd;
                        let model = q("model").and_then(|f| crate::speech_models::named(&f)).map(|m| m.folder);
                        // `do=voices` opens the voice menu; `do=voice&id=` picks one; `do=preview` hears it.
                        let cmd = match (q("do").as_deref(), model) {
                            (Some("voices"), _) => {
                                self.ensure_settings_menu(cx);
                                self.open_voice_menu();
                                None
                            }
                            // `do=narrators&agent=` opens that menu; `do=narrator&agent=&value=` picks.
                            (Some("narrators"), _) if q("agent").is_some() => {
                                self.ensure_settings_menu(cx);
                                self.open_narrator_menu(&q("agent").unwrap_or_default());
                                None
                            }
                            (Some("narrator"), _) if q("agent").is_some() && q("value").is_some() => {
                                self.choose_narrator(&format!("agent.{}.voice_model", q("agent").unwrap_or_default()), q("value").unwrap_or_default());
                                None
                            }
                            (Some("cancel"), _) => Some(Cmd::ModelCancel),
                            (Some("preview"), _) => Some(Cmd::VoicePreview),
                            (Some("voice"), _) if q("id").is_some() => Some(Cmd::VoiceChoose(q("id").unwrap_or_default())),
                            (Some("download"), Some(f)) => Some(Cmd::ModelDownload(f)),
                            (Some("remove"), Some(f)) => Some(Cmd::ModelRemove(f)),
                            (Some("choose"), Some(f)) => Some(Cmd::ModelChoose(f)),
                            _ => return refuse(BAD, "do= must be download, remove, choose (with model= a catalogue folder), cancel, voices, voice (with id=) or preview"),
                        };
                        if let Some(cmd) = cmd {
                            self.press(format!("speech {cmd:?}"));
                            crate::speech::send(cmd);
                        }
                    }
                    // A field typed into, saved with Return, or cleared with its ✕, as a person does.
                    Some(act @ ("edit" | "save" | "clear")) => {
                        let layer = match q("layer").as_deref() {
                            Some("global") => crate::settings::Layer::Global,
                            Some("project") => crate::settings::Layer::Project,
                            _ => return refuse(BAD, "layer= must be global or project"),
                        };
                        let Some(key) = q("key") else { return refuse(BAD, "key= is required") };
                        if self.settings.setting_in(&key, layer).is_none() {
                            return refuse(MISSING, "that layer draws no field for this key");
                        }
                        let field = self.settings.field(layer, &key);
                        match act {
                            "edit" => {
                                self.edit_setting(field.clone());
                                self.settings.type_text(&field, &q("text").unwrap_or_default());
                            }
                            "save" => {
                                self.save_setting(&field);
                                self.settings_edit = None;
                            }
                            _ => self.clear_setting(&field),
                        }
                    }
                    _ => return refuse(BAD, "action must be open, close, tab, project, speech, edit, save or clear"),
                }
                None
            }
            // Settings › Artifacts' buttons, and the edited-files sheet's.
            "/builtins" => {
                let name = q("name").unwrap_or_default();
                let action = q("action");
                if matches!(action.as_deref(), Some("install" | "update" | "remove" | "ask-remove")) && name.is_empty() {
                    return refuse(BAD, "name= is required");
                }
                match action.as_deref() {
                    Some("ls") => self.ask_builtins(),
                    Some("install") => self.install_builtin(&name),
                    Some("update") => self.update_builtin(&name, wheel_proto::OnEdited::Ask),
                    Some("remove") => self.remove_builtin(&name),
                    // The Remove button: asks first.
                    Some("ask-remove") => self.ask_remove_builtin(&name, &[]),
                    Some("edited") => {
                        let Some((shown, _)) = self.settings.builtins.edited.clone() else { return refuse(MISSING, "no edited-files sheet is open") };
                        match q("choice").as_deref() {
                            Some("replace") => self.update_builtin(&shown, wheel_proto::OnEdited::Replace),
                            Some("keep") => self.update_builtin(&shown, wheel_proto::OnEdited::Keep),
                            Some("cancel") => self.settings.builtins.edited = None,
                            _ => return refuse(BAD, "choice must be replace, keep or cancel"),
                        }
                    }
                    _ => return refuse(BAD, "action must be ls, install, update, remove, ask-remove or edited"),
                }
                None
            }
            // Presses the folder line of an empty pane's picker (`pane=<id>`): the New Space folder picker opens to choose the pane's folder.
            "/picker/folder" => {
                let Some(pane) = q("pane") else { return refuse(BAD, "pane= is required") };
                if !self.spaces.shown_pane(&pane).is_some_and(|l| l.kind == "empty") {
                    return refuse(MISSING, "no empty pane with that id in the shown spaces");
                }
                self.pick_pane_folder(&pane);
                None
            }
            "/palette" => {
                match q("action").as_deref() {
                    Some("open") => self.open_command_palette(if q("mode").as_deref() == Some("new_space") { crate::command_palette::Mode::NewSpace } else { crate::command_palette::Mode::Root }),
                    Some("close") => self.close_command_palette(),
                    Some("type") => self.command_palette_typed(&q("text").unwrap_or_default()),
                    Some("select") => self.command_palette_select(q("index").and_then(|i| i.parse().ok()).unwrap_or(0)),
                    Some("run") => self.command_palette_run(cx),
                    _ => return refuse(BAD, "action must be open, close, type, select or run"),
                }
                None
            }
            "/pairing" => {
                match q("action").as_deref() {
                    Some("open") => self.show_pairing_window(),
                    Some("close") => self.close_pairing_window(),
                    _ => return refuse(BAD, "action must be open or close"),
                }
                None
            }
            // A press on notice `id`'s button `action`, as the pointer's press runs it.
            "/toast/act" => {
                let (id, action) = (q("id").unwrap_or_default(), q("action").unwrap_or_default());
                let Some(act) = self.toasts().into_iter().find(|t| t.id == id).and_then(|t| t.actions.into_iter().find(|a| a.id == action)).map(|a| a.act) else {
                    return refuse(BAD, "no notice with that id has that action");
                };
                self.run_toast_action(&act, cx);
                None
            }
            "/toast/clear" => {
                self.posted.clear();
                None
            }
            // A click on the pill on top of the stack: open every notice past the limit, or close them again.
            "/toast/more" => {
                self.toggle_toasts_all();
                None
            }
            // The tray chip dragged from where it sits and let go at `x`,`y` (window points), as a person's drag does.
            "/tray/drop" => {
                let num = |name: &str| q(name).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite());
                let (Some(x), Some(y)) = (num("x"), num("y")) else { return refuse(BAD, "x= and y= are required") };
                let Some(chip) = self.tray_chip_rect() else { return refuse(MISSING, "the space has no tray chip") };
                self.tray_press(chip.x + chip.w / 2., chip.y + chip.h / 2.);
                self.tray_move(x, y);
                self.tray_release(x, y);
                cx.notify();
                return ok(self.tray_json());
            }
            // The tray chip's click (`/tray/toggle`), and a press on a row (`/tray/row?pane=&site=grid|popped`).
            "/tray/toggle" => {
                self.toggle_tray();
                return ok(self.tray_json());
            }
            "/tray/row" => {
                let site = match q("site").as_deref() {
                    Some("grid") => wheel_proto::PaneSite::Grid,
                    Some("popped") => wheel_proto::PaneSite::Popped,
                    _ => return refuse(BAD, "site is grid or popped"),
                };
                let Some(pane) = q("pane").filter(|p| self.spaces.site_of(p).is_some()) else { return refuse(MISSING, "pane= names no pane of this window") };
                self.tray_choose(&pane, site);
                return ok(self.tray_json());
            }
            // The sidebar toggle and its rows: `open` is true, false or toggle; `space` clicks that space's row.
            "/sidebar" => {
                let open = match q("open").as_deref() {
                    None => None,
                    Some("true") => Some(true),
                    Some("false") => Some(false),
                    Some("toggle") => Some(!self.win.sidebar_open),
                    Some(_) => return refuse(BAD, "open is true, false or toggle"),
                };
                if let Some(space) = q("space") && !self.spaces.iter().any(|s| s.id == space) {
                    return refuse(MISSING, "no space with that id");
                }
                if let Some(open) = open {
                    self.set_sidebar(open);
                }
                if let Some(space) = q("space") {
                    self.show_space_anywhere(&space);
                }
                if let Some(width) = q("width").and_then(|w| w.parse::<f32>().ok()) {
                    self.win.sidebar_width = crate::sidebar::width_at(width);
                }
                None
            }
            // Scroll the sidebar's list to `y` points (clamped to its range; `y=end` for the bottom).
            "/sidebar/scroll" => {
                if !self.sidebar_shown() {
                    return refuse(MISSING, "the sidebar is not showing");
                }
                let to = match q("y").as_deref() {
                    Some("end") => f32::MAX / 4.,
                    Some(y) => match y.parse::<f32>() { Ok(y) => y, Err(_) => return refuse(BAD, "y is a number or end") },
                    None => return refuse(BAD, "y= is required"),
                };
                self.scroll_sidebar(to - self.win.sidebar_scroll);
                None
            }
            // A press on one of the sidebar's own controls: `id` is toggle, palette, new, settings, add-host,
            // new-session, fold, new-tab or fold-session; `host=&space=` presses another host's tab instead.
            "/sidebarpress" => {
                if !self.sidebar_shown() {
                    return refuse(MISSING, "the sidebar is not showing");
                }
                if let Some(space) = q("space") {
                    // Another host's tab: this window moves there.
                    let Some(host) = q("host") else { return refuse(BAD, "host= is required with space=; /spacetap presses this host's tabs") };
                    let groups = crate::directory::groups();
                    let Some(session) = groups.iter().find(|g| g.key == host).and_then(|g| g.tabs.iter().find(|(_, tabs)| tabs.iter().any(|t| t.id == space)).map(|(s, _)| s.clone())) else { return refuse(MISSING, "no such tab on that host") };
                    self.show_away(&host, &session, &space);
                } else {
                    match q("id").as_deref() {
                        Some("toggle") => self.press_title(&header::Hit::Sidebar),
                        Some("palette") => self.press_title(&header::Hit::Palette),
                        Some("new") => self.press_title(&header::Hit::NewSpace),
                        Some("settings") => self.press_title(&header::Hit::Settings),
                        Some("add-host") => self.begin_add_server(),
                        Some("filter") => self.open_sidebar_filter(),
                        Some("filter-clear") => self.close_sidebar_filter(),
                        Some("more") => self.toggle_sidebar_more(),
                        // A host's New Session and fold: `host=` names it, this window's host when absent.
                        Some("new-session") => {
                            let host = q("host").unwrap_or_else(|| self.server().to_owned());
                            self.sidebar_new_session(&host);
                        }
                        Some("fold") => {
                            let host = q("host").unwrap_or_else(|| self.server().to_owned());
                            self.fold_host(&host);
                        }
                        // A host's update mark.
                        Some("update") => {
                            let host = q("host").unwrap_or_else(|| self.server().to_owned());
                            self.press_host_update(&host);
                        }
                        // A host's not-connected mark.
                        Some("retry") => {
                            let host = q("host").unwrap_or_else(|| self.server().to_owned());
                            self.press_host_retry(&host);
                        }
                        // A session divider's New Tab and fold: `session=` names it, on `host=` or this window's host.
                        Some(id @ ("new-tab" | "fold-session")) => {
                            let host = q("host").unwrap_or_else(|| self.server().to_owned());
                            let Some(session) = q("session") else { return refuse(BAD, "session= is required with new-tab and fold-session") };
                            if id == "new-tab" { self.sidebar_new_tab(&host, &session) } else { self.fold_session(&host, &session) }
                        }
                        _ => return refuse(BAD, "id is toggle, views, palette, new, settings, add-host, new-session, fold, update, retry, new-tab or fold-session, or space= with host="),
                    }
                }
                None
            }
            // What a click on a space's row runs: the space shows.
            "/spacetap" => {
                let Some(space) = q("space") else { return refuse(BAD, "space= is required") };
                let Some(r) = self.space_hit_rect(&space) else { return refuse(MISSING, "no such space in this window") };
                self.space_press_down(&space, r.x + r.w / 2., r.y + r.h / 2.);
                self.pointer_up(cx);
                None
            }
            // A space drag without a pointer: `action` is start (`space`), hover (`target`: sidebar:<index>
            // or window for this window, session:<session>:<index>, sidebar:<window>:<index>,
            // window:<window>, card:<session>:<index> or desktop), drop or cancel.
            "/spacedrag" => {
                match q("action").as_deref() {
                    Some("start") => {
                        let Some(space) = q("space") else { return refuse(BAD, "space= is required") };
                        if !self.spaces.iter().any(|s| s.id == space) {
                            return refuse(MISSING, "no such space");
                        }
                        let at = self.space_hit_rect(&space).map(|r| (r.x + r.w / 2., r.y + r.h / 2.)).unwrap_or_default();
                        self.begin_space_drag(&space, false, at);
                    }
                    Some("hover") => {
                        if self.space_drag.is_none() {
                            return refuse("409 Conflict", "no space drag in progress");
                        }
                        let Some(target) = q("target").and_then(|t| debug_space_target(&t, &self.window_id)) else {
                            return refuse(BAD, "target is sidebar:<index>, window, sidebar:<window>:<index>, window:<window>, card:<session>:<index> or desktop");
                        };
                        self.hover_space_drag(Some(target));
                    }
                    Some("drop") => self.end_space_drag(cx),
                    Some("cancel") => self.cancel_space_drag(false),
                    _ => return refuse(BAD, "action is start, hover, drop or cancel"),
                }
                None
            }
            // A pane drag without a pointer: `action` is start (`pane`), hover (`target` space:<id>,
            // new-space, or pane:<id>:<zone> with zone center, left, right, up or down), drop or cancel.
            "/panedrag" => {
                match q("action").as_deref() {
                    Some("start") => {
                        let Some(pane) = q("pane") else { return refuse(BAD, "pane= is required") };
                        let Some(leaf) = self.spaces.shown_pane(&pane).cloned() else { return refuse(MISSING, "no such pane") };
                        let label = self.pane_label(&leaf);
                        self.begin_pane_drag(&pane, &label, (0., 0.), (0., 0.), false);
                    }
                    Some("hover") => {
                        if self.pane_drag.is_none() {
                            return refuse("409 Conflict", "no pane drag in progress");
                        }
                        let target = q("target").unwrap_or_default();
                        if let Some(point) = target.strip_prefix("at:") {
                            // The pointer at (x,y) in this window: the target the sidebar's slots and the grid's zones give it.
                            let Some((x, y)) = point.split_once(',').and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?))) else { return refuse(BAD, "target is at:<x>,<y>") };
                            let drag = self.pane_drag.as_ref().map(|d| d.pane.clone()).unwrap_or_default();
                            let home = self.spaces.holding(&drag).map(|s| s.id.clone());
                            let away = match crate::sidebar::pane_target(x, y, &[self.drop_window((0., 0.))], None, &drag, home.as_deref()) {
                                crate::sidebar::PaneTarget::Away(away, _) => Some(away),
                                _ => None,
                            };
                            self.hover_grid_drop(None);
                            self.name_pane_away(away);
                            self.arm_pane_hold(cx);
                        } else if let Some(rest) = target.strip_prefix("pane:") {
                            let Some((pane, zone)) = rest.rsplit_once(':').and_then(|(p, z)| crate::grid_drop::Zone::parse(z).map(|z| (p.to_owned(), z))) else {
                                return refuse(BAD, "target is pane:<id>:<center|left|right|up|down>");
                            };
                            self.hover_pane_drag(None);
                            self.hover_grid_drop(Some(crate::grid_drop::GridDrop { target: pane, zone }));
                        } else {
                            use crate::sidebar::PaneAway;
                            let away = match target.as_str() {
                                "new-space" => PaneAway::NewSpace(self.window_id.clone()),
                                "desktop" => PaneAway::Desktop,
                                t if t.starts_with("new-space:") => PaneAway::NewSpace(t[10..].to_owned()),
                                t if t.starts_with("space:") => PaneAway::End(t[6..].to_owned()),
                                t if t.starts_with("beside:") => {
                                    let Some((pane, dir)) = t[7..].rsplit_once(':').and_then(|(p, d)| match crate::grid_drop::Zone::parse(d) {
                                        Some(crate::grid_drop::Zone::Edge(dir)) => Some((p.to_owned(), dir)),
                                        _ => None,
                                    }) else {
                                        return refuse(BAD, "target is beside:<pane>:<left|right|up|down>");
                                    };
                                    let Some(space) = self.spaces.holding(&pane).map(|s| s.id.clone()) else { return refuse(MISSING, "no such pane") };
                                    PaneAway::Beside { pane, dir, space }
                                }
                                _ => return refuse(BAD, "target is space:<id>, new-space[:<window>], desktop, beside:<pane>:<dir> or pane:<id>:<zone>"),
                            };
                            self.hover_grid_drop(None);
                            self.name_pane_away(Some(away));
                            self.arm_pane_hold(cx);
                        }
                    }
                    Some("drop") => self.end_pane_drag(cx),
                    Some("cancel") => self.cancel_pane_drag(),
                    _ => return refuse(BAD, "action is start, hover, drop or cancel"),
                }
                None
            }
            // Where every pane's header puts a control, as Settings › Interface › Pane header does:
            // `control` (a Swift HeaderControl name) and `placement` bar|menu|off, or `reset`.
            "/paneheader" => {
                if q("reset").is_some() {
                    self.reset_header_layout();
                } else {
                    let (Some(control), Some(placement)) = (q("control").as_deref().and_then(crate::pane_header::Control::named), q("placement").as_deref().and_then(crate::pane_header::Placement::named)) else {
                        return refuse(BAD, "control= and placement= (bar, menu or off) are required");
                    };
                    self.set_header_placement(control, placement);
                }
                None
            }
            // A pane header's menu and buttons: `action` open (`pane`, optional `x`, `y`), close, or
            // run (`pane`, `item`: a menu item's id or a header button's).
            "/panemenu" => {
                match q("action").as_deref() {
                    Some("open") => {
                        let Some(pane) = q("pane").filter(|p| !self.header_menu(p, 0).is_empty()) else { return refuse(MISSING, "pane= names no pane in the grid") };
                        let num = |k: &str| q(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(40.);
                        self.open_pane_menu(&pane, num("x"), num("y"));
                    }
                    Some("close") => self.close_pane_menu(),
                    Some("run") => {
                        let (Some(pane), Some(item)) = (q("pane"), q("item")) else { return refuse(BAD, "pane= and item= are required") };
                        if !self.choose_header_menu(&item, &pane) {
                            return refuse("409 Conflict", "the pane menu offers no such enabled item");
                        }
                    }
                    _ => return refuse(BAD, "action is open, close or run"),
                }
                None
            }
            // The Connections page's field: begin opens it, `name=` is the address then the pairing
            // code, commit and cancel are Return and Esc.
            "/rename" if q("kind").as_deref() == Some("server") => {
                match q("action").as_deref() {
                    Some("begin") => self.begin_add_server(),
                    Some("commit") => {
                        if let Some(name) = q("name") {
                            self.add_host.draft = name;
                        }
                        self.commit_add_host();
                    }
                    Some("cancel") => self.cancel_add_host(),
                    _ => return refuse(BAD, "action is begin, commit or cancel"),
                }
                None
            }
            // The window's name field (`kind=window`) and the Rename Session card (`kind=session&id=`):
            // begin, commit with `name=`, or cancel, as Return and Esc do.
            "/rename" if matches!(q("kind").as_deref(), Some("window" | "session")) => {
                let target = match q("kind").as_deref() {
                    Some("session") => {
                        let Some(id) = q("id").filter(|id| self.sessions.iter().any(|s| &s.id == id)) else { return refuse(MISSING, "id= names no session") };
                        NameTarget::Session(id)
                    }
                    _ => NameTarget::Window,
                };
                let begin = |this: &mut Self| match &target {
                    NameTarget::Window => this.begin_window_rename(),
                    NameTarget::Session(id) => this.begin_session_rename(id),
                };
                match q("action").as_deref() {
                    Some("begin") => begin(self),
                    Some("commit") => {
                        if self.name_edit.as_ref().map(|e| std::mem::discriminant(&e.target)) != Some(std::mem::discriminant(&target)) {
                            begin(self);
                        }
                        if let Some(name) = q("name") && let Some(edit) = self.name_edit.as_mut() {
                            edit.draft = name;
                        }
                        self.commit_name_edit();
                    }
                    Some("cancel") => self.cancel_name_edit(),
                    _ => return refuse(BAD, "action is begin, commit or cancel"),
                }
                None
            }
            // Renaming as the field does it: `action` is begin (the menu item), commit (Return, with `name`) or cancel (Escape).
            "/rename" => {
                let Some(id) = q("id") else { return refuse(BAD, "kind=space|window|session is required, with id= for a space or a session") };
                if q("kind").as_deref() != Some("space") {
                    return refuse(BAD, "kind is space, window or session");
                }
                if !self.spaces.iter().any(|s| s.id == id) {
                    return refuse(MISSING, "no such space");
                }
                match q("action").as_deref() {
                    Some("begin") => self.begin_rename(&id),
                    Some("commit") => {
                        if self.rename.as_ref().map(|r| r.space.as_str()) != Some(id.as_str()) {
                            self.begin_rename(&id);
                        }
                        if let Some(name) = q("name") && let Some(r) = self.rename.as_mut() {
                            r.draft = name;
                        }
                        self.commit_rename();
                    }
                    Some("cancel") => self.cancel_rename(),
                    _ => return refuse(BAD, "action is begin, commit or cancel"),
                }
                None
            }
            // A space's menu: `space` opens it (with `item`, runs that item as the menu would).
            // `space` is also `tab:<space>`, `tabmove:<space>` or `session:<host>:<id>`, the
            // right-click menus; `x` and `y` place the menu.
            "/spacemenu" => {
                let Some(space) = q("space") else { return refuse(BAD, "space= is required") };
                if self.space_menu_items(&space).is_empty() {
                    return refuse(MISSING, "no such space");
                }
                match q("item") {
                    Some(item) => {
                        if crate::menu::find(&self.space_menu_items(&space), &item).is_none() {
                            return refuse(MISSING, "no such menu item");
                        }
                        self.run_space_menu(&item, &space, cx);
                    }
                    None => {
                        let under = self.space_hit_rect(space.strip_prefix("tab:").unwrap_or(&space)).map(|r| (r.x + 20., r.y + r.h)).unwrap_or_default();
                        let given = |key| q(key).and_then(|v| v.parse::<f32>().ok());
                        self.open_space_menu(&space, given("x").unwrap_or(under.0), given("y").unwrap_or(under.1));
                    }
                }
                None
            }
            // A press on a title-row control by its id (`sidebar`, `session`, `mode`, `plugin-<id>`,
            // `processes`, `palette`, `pin`, `new-space`, `host`, `tab-<space>`, `eye`), through the row's own press.
            "/title" => {
                let Some(id) = q("id") else { return refuse(BAD, "id= is required") };
                let Some(chip) = self.header_chips().into_iter().find(|c| header::frame_id(&c.hit).as_deref() == Some(id.as_str())) else {
                    return refuse(MISSING, "no title-row control with that id");
                };
                self.press_title(&chip.hit);
                None
            }
            // The views pinned to the title row (ADR-0064): `modes=` a comma list of mode ids, first
            // leftmost, and `count=` how many the row draws; what is absent keeps its value.
            "/views/pins" => {
                let mut pins = self.view_pins();
                if let Some(modes) = q("modes") {
                    pins.modes = modes.split(',').map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned).collect();
                }
                if let Some(count) = q("count") {
                    let Ok(n) = count.parse::<usize>() else { return refuse(BAD, "count is a number") };
                    pins.count = n;
                }
                self.set_view_pins(pins);
                None
            }
            // Settings › General › Views' drop: view `mode=` to place `index=` of the pins
            // (`to=pinned`), or to More (`to=more`).
            "/views/move" => {
                let Some(mode) = q("mode") else { return refuse(BAD, "mode= is required") };
                let pinned = match q("to").as_deref() { Some("pinned") => true, Some("more") => false, _ => return refuse(BAD, "to is pinned or more") };
                let index = q("index").and_then(|i| i.parse().ok()).unwrap_or(usize::MAX);
                self.move_view_pin(&mode, pinned, index);
                None
            }
            // The mode or agents menu: open (`menu=mode|agents`), close, or select a row (`item=`).
            "/titlemenu" => {
                match q("action").as_deref() {
                    Some("open") => {
                        let menu = match q("menu").as_deref() { Some("mode") => TitleMenu::Mode, Some("agents") => TitleMenu::Agents, _ => return refuse(BAD, "menu is mode or agents") };
                        if self.title_menu != Some(menu) {
                            self.toggle_title_menu(menu);
                        }
                    }
                    Some("close") => self.close_title_menu(),
                    Some("select") => {
                        let Some(item) = q("item") else { return refuse(BAD, "item= is required") };
                        if self.title_menu.is_none() {
                            return refuse(BAD, "no title menu is open");
                        }
                        self.run_title_menu(&item);
                    }
                    _ => return refuse(BAD, "action is open, close or select"),
                }
                None
            }
            // The host and space switcher: open, close, type the filter, move the selection, or choose a row.
            "/switcher" => {
                match q("action").as_deref() {
                    Some("open") => {
                        if !self.switcher_open() {
                            self.open_switcher();
                        }
                    }
                    Some("close") => self.close_title_menu(),
                    Some("type") if self.switcher_open() => self.switcher_typed(&q("text").unwrap_or_default()),
                    Some("key") if self.switcher_open() => {
                        let Some(key) = q("key") else { return refuse(BAD, "key= is required") };
                        if !self.switcher_key(&key) {
                            return refuse(BAD, "key is escape, up, down, tab or enter");
                        }
                    }
                    Some("select") if self.switcher_open() => {
                        let Some(item) = q("item") else { return refuse(BAD, "item= is required") };
                        self.run_switcher(&item);
                    }
                    Some("type" | "key" | "select") => return refuse(BAD, "the switcher is not open"),
                    _ => return refuse(BAD, "action is open, close, type, key or select"),
                }
                None
            }
            "/mode" => {
                let Some(mode) = q("mode") else { return refuse(BAD, "mode= is required") };
                if !self.mode_offered(&mode) {
                    return refuse(BAD, "mode is one the window offers: spaces or agents");
                }
                self.set_mode(&mode);
                None
            }
            "/pin" => {
                match q("on").as_deref() {
                    Some("true") => self.set_pinned(true),
                    Some("false") => self.set_pinned(false),
                    _ => return refuse(BAD, "on is true or false"),
                }
                None
            }
            // Little windows, as the Swift app's `/window?action=little|littleback|littlegoto|
            // littleclosebutton`: on a main window `open`, `goto` and `back` take `space=`; on the
            // little window itself (`window=<id>`) `back` is the strip's back icon and `close` its red light.
            "/little" => {
                let space = q("space").map(|s| crate::windows::space_id(&s, &self.spaces));
                match (q("action").as_deref(), space) {
                    (Some("close"), None) if self.is_little() => self.request_close_window(),
                    (Some("back"), None) if self.is_little() => self.little_back(),
                    (Some(_), Some(Err(e))) => return refuse("404 Not Found", &e),
                    (Some("open"), Some(Ok(space))) => {
                        if self.open_little(&space, cx).is_none() {
                            return refuse("409 Conflict", "the layout places that space nowhere");
                        }
                    }
                    (Some("goto" | "back"), Some(Ok(space))) if self.little_showing(&space).is_none() => return refuse("404 Not Found", "no little window shows that space"),
                    (Some("goto"), Some(Ok(space))) => self.go_to_little(&space, cx),
                    (Some("back"), Some(Ok(space))) => self.bring_back(&space, cx),
                    _ => return refuse(BAD, "action is open, goto or back with space=, or back or close on a little window"),
                }
                None
            }
            // The Usage window and the strip, as the Swift app's `/usage`: open, close, refresh
            // (`due_only=true` for the timer's read), a window's meter level, a label or an agent toggle.
            "/usage" => {
                match q("action").as_deref() {
                    Some("open") => self.open_usage(),
                    Some("close") => self.close_usage(),
                    Some("refresh") => self.refresh_usage(q("due_only").as_deref() == Some("true")),
                    Some("meter") => {
                        let Some(row) = q("row") else { return refuse(BAD, "row=<agent>:<window> is required") };
                        let Some((agent, window)) = row.split_once(':') else { return refuse(BAD, "row=<agent>:<window> is required") };
                        let level = match q("level").as_deref() {
                            Some("off") => None,
                            Some("meter") => Some(wheel_proto::UsageMeterLevel::Meter),
                            Some("full") => Some(wheel_proto::UsageMeterLevel::Full),
                            _ => return refuse(BAD, "level is off, meter or full"),
                        };
                        self.set_meter(agent, window, level);
                    }
                    Some("label") => {
                        let Some(label) = q("label") else { return refuse(BAD, "label= is required") };
                        if !crate::strip::LABELS.contains(&label.as_str()) {
                            return refuse(BAD, "label is billing, folder or email");
                        }
                        let on = self.settings.usage.labels.contains(&label);
                        if q("on").as_deref().map(|v| v == "true") != Some(on) {
                            self.toggle_usage_label(&label);
                        }
                    }
                    Some("agent") => {
                        let Some(agent) = q("agent") else { return refuse(BAD, "agent= is required") };
                        let Some(info) = self.settings.usage.agents.iter().find(|a| a.id == agent) else { return refuse(MISSING, "no such usage agent") };
                        if q("on").as_deref().map(|v| v == "true") != Some(info.shown) {
                            self.toggle_usage_agent(&agent);
                        }
                    }
                    _ => return refuse(BAD, "action is open, close, refresh, meter, label or agent"),
                }
                None
            }
            // The hover preview as the pointer drives it: `space` holds the pointer over its row, none lets it go.
            "/preview" => {
                match q("space") {
                    Some(space) => {
                        if !self.spaces.iter().any(|s| s.id == space) {
                            return refuse(MISSING, "no such space");
                        }
                        self.row_hover(Some(space));
                    }
                    None => self.row_hover(None),
                }
                self.tick_preview(cx);
                None
            }
            _ => return refuse(MISSING, "no such route"),
        };
        cx.notify();
        // `quiet=1` answers without the state, so a recorded run builds none of its own.
        if q("quiet").as_deref() == Some("1") {
            return ok(answer.unwrap_or_else(|| json!({})));
        }
        ok(answer.unwrap_or_else(|| self.state_json()))
    }

    /// Give `agent`'s composer the keyboard, as `/agent/focus` does; false when no pane shows it.
    pub fn focus_agent(&mut self, agent: &str) -> bool {
        let Some(pane) = self.spaces.shown_agent(agent).map(|l| l.id.clone()) else { return false };
        self.focus_pane(&pane);
        true
    }

    /// `/metrics`: `action` start or stop a recording (`metrics.rs`), or none to read it.
    fn metrics_answer(&mut self, action: Option<&str>) -> Answer {
        let bodies = self.bodies.draws.clone();
        let resizes: HashMap<String, usize> = self.terms.sent_grids.iter().map(|(t, sent)| (t.clone(), sent.len())).collect();
        match action {
            Some("start") => self.metrics.borrow_mut().start(bodies.clone(), resizes.clone()),
            Some("stop") => self.metrics.borrow_mut().stop(bodies.clone(), resizes.clone()),
            None => {}
            Some(_) => return refuse(BAD, "action is start or stop"),
        }
        let pane_of: HashMap<String, String> = self.terms.panes.iter().map(|(pane, t)| (t.term.clone(), pane.clone())).collect();
        ok(self.metrics.borrow().report(&bodies, &resizes, &pane_of))
    }

    /// Where the title row's controls are, for a check that presses them with real events:
    /// `title_buttons` by their ids, and the title.
    fn geometry_json(&self) -> Value {
        let row = self.title_row();
        json!({"viewport": [self.win.viewport.0, self.win.viewport.1], "title_buttons": self.title_button_frames(),
            "title": row.chips.iter().find(|c| c.hit == Hit::Title).map(|c| json!({"label": c.label, "frame": [c.rect.x, c.rect.y, c.rect.w, c.rect.h]}))})
    }

    /// The pane a press at (`x`, `y`) reaches: the pane whose native view the window's hit test
    /// finds there, else the topmost pane GPUI draws there (a card's over the grid's).
    fn pane_under(&self, x: f32, y: f32) -> Option<String> {
        let hit = self.native.call(json!({"op": "hit", "point": [x, y]}));
        if let Some(pane) = hit["pane"].as_str() {
            return Some(pane.split_once('#').map_or(pane, |(host, _)| host).to_owned());
        }
        self.scene().0.into_iter().rev().find(|p| crate::sidebar::contains(p.rect, x, y)).map(|p| p.leaf.id)
    }

    /// What this client holds of its wheeld, for `/state`'s `loaded_servers`.
    pub fn loaded_json(&self) -> Value {
        let native = self.native.status();
        let loads: serde_json::Map<String, Value> = self.opened.keys().map(|pane| (pane.clone(), native["panes"][pane.as_str()]["loads"].clone())).collect();
        json!({
            "server": self.server(), "shown": !self.is_parked(), "link": format!("{:?}", self.link),
            "resets": self.resets, "attaches": self.attaches, "loads": loads,
            "transcripts": self.transcripts.iter().map(|(agent, t)| (agent.clone(), json!(t.rows.len()))).collect::<serde_json::Map<_, _>>(),
            "terminals": self.terms.models.len(), "plugins": self.plugins.keys().collect::<Vec<_>>(),
        })
    }
    /// The client as JSON: what the Swift app's `/state` carries where the GPUI client has it.
    pub fn state_json(&self) -> Value {
        let native = self.native.status();
        let layers = self.layers();
        let leaves: Vec<&Placed> = layers.iter().flat_map(|l| &l.leaves).collect();
        let mut panes = serde_json::Map::new();
        for space in self.spaces.iter() {
            for leaf in space.shown() {
                let placed = leaves.iter().find(|p| p.leaf.id == leaf.id);
                let level = placed.map_or(0, |p| self.header_level_for(leaf, p.rect.w));
                let mut entry = json!({
                    "space": space.id, "kind": leaf.kind, "label": leaf.label, "term": leaf.term, "url": leaf.url, "agent": leaf.agent,
                    "harness": leaf.harness, "program": leaf.program, "tile": header::tile(leaf).name(), "status": leaf.status, "visible": placed.is_some(), "site": space.site_of(&leaf.id).map(|s| s.name()),
                    "menu": super::menu::json(&self.header_menu(&leaf.id, self.header_level(&leaf.id))),
                    "header_buttons": self.header_button_frames(&leaf.id),
                    "header_order": self.header_buttons_at(&leaf.id, level).iter().map(|b| b.id).collect::<Vec<_>>(),
                    "header_level": level,
                    "more_menu": self.header_menu(&leaf.id, level).iter().map(|i| i.id.clone()).collect::<Vec<_>>(),
                    "frame": placed.map(|p| json!([p.rect.x, p.rect.y, p.rect.w, p.rect.h])),
                    "opacity": self.grid_opacity(&leaf.id),
                    "native": self.native_panes.contains(&leaf.id), "holes": self.placed.get(&leaf.id).map(|(_, _, holes, _)| holes.clone()), "focused": self.focus.current.as_deref() == Some(leaf.id.as_str()),
                    "picker": self.picker_json(&leaf.id),
                    "browser": self.browsers.get(&leaf.id).map(|b| json!({"address": b.address, "failure": b.failure, "loading": b.loading, "can_go_forward": b.can_go_forward})),
                    "bridge": native["panes"][leaf.id.as_str()],
                    "mirror": leaf.mirror.as_ref().map(|m| json!({"source": m.source, "title": m.title})),
                });
                if leaf.kind == "terminal" {
                    entry["terminal"] = self.term_json(&leaf.id);
                }
                if leaf.kind == "files" {
                    entry["files"] = self.files_json(&leaf.id);
                }
                if let Some(agent) = &leaf.agent {
                    entry["draft"] = json!(self.drafts.get(&self.keys.of(agent)).cloned().unwrap_or_default());
                    entry["rows"] = json!(self.transcripts.get(agent).map(|t| t.rows.len()).unwrap_or(0));
                    entry["scroll"] = json!(self.column_scroll(agent).map(|(top, offset, following)| json!({"top": top, "offset": offset, "following": following})));
                    entry["last_reply"] = json!(self.transcripts.get(agent).and_then(|t| t.rows.iter().rev().find_map(|r| match &r.kind {
                        crate::transcript::Kind::Reply(text) => Some(text.clone()),
                        _ => None,
                    })));
                    entry["perm_card"] = self.perm_card_json(&leaf.id);
                    entry["footer"] = self.running_json(agent);
                    entry["composer"] = self.composer_json(agent, leaf.harness.as_deref().unwrap_or(""));
                    entry["zones"] = self.zones_json(agent);
                    // The size the transcript is told to draw at, and the size its first drawn message or reply was laid out at.
                    let drawn = self.drawn.borrow().iter().find(|d| d.agent == *agent && matches!(d.kind, "reply" | "user")).and_then(|d| d.layout.line_layouts().first().map(|l| f32::from(l.unwrapped_layout.font_size)));
                    entry["chat"] = json!({"font_size": self.chat_type(agent).size, "drawn_font_size": drawn, "line_height": self.chat_type(agent).line_height, "paragraph_spacing": self.chat_type(agent).paragraph_spacing, "font_family": self.chat_type(agent).family, "bold_weight": self.chat_type(agent).bold_weight, "accent_bold": self.chat_type(agent).accent_bold, "strong_text": self.chat_type(agent).strong_text});
                    entry["conversation_error"] = json!(self.conversations.errors.get(agent));
                }
                panes.insert(leaf.id.clone(), entry);
            }
        }
        let procs: serde_json::Map<String, Value> = self.procs.by_space.iter().map(|(space, list)| (space.clone(), json!(list))).collect();
        let mut out = json!({
            "window_info": self.window_json(),
            "daemon_url": self.endpoint.ws.split('?').next().unwrap_or_default(),
            "connection": match &self.link { Link::Connecting => "connecting".to_owned(), Link::Up => "connected".to_owned(), Link::Down(why) => format!("unreachable: {why}"), Link::Incompatible { .. } => "incompatible".to_owned() },
            "banner": self.link.banner(),
            "server_offer": self.server_offer.as_ref().map(|o| json!({"protocol": o.protocol, "compat": o.compat, "client_compat": wheel_proto::COMPAT, "lacks": o.lacks()})),
            "daemon_service": super::server::with(|sv| sv.control.service().map(|s| json!({"label": s.label, "instance": s.instance, "listen": s.listen, "status": sv.service_status, "bundled_source": s.bundled_source, "running_source": self.running_source(), "update": self.restart_waiting()}))).flatten(),
            "server": super::server::with(|sv| json!({
                "status": self.server_status_word().word,
                "control": sv.control.unavailable().unwrap_or("available"),
                "control_kind": sv.control.kind(),
                "restart_available": sv.control.available(),
                "restarting": sv.busy == Some(crate::server::Op::Restart),
                "busy": sv.busy.map(|op| format!("{op:?}")),
                "problem": sv.problem,
                "stopped_by_menu": sv.stopped_by_menu,
                "notice": self.server_stopped_notice().then(|| json!({"title": super::title::SERVER_STOPPED_TITLE, "hint": super::title::SERVER_STOPPED_HINT, "grid_drawn": self.grid_drawn.len()})),
                "restart_waiting": self.restart_waiting(),
                "banner": self.toasts().iter().any(|t| t.id == "server-update"),
                "restart_expected": sv.watch.restart_expected,
                "rollback_offer": sv.watch.rollback_offer.as_ref().map(|o| json!({"target": o.target, "seconds_left": (o.deadline.saturating_sub(super::settings::now_ms())) as f64 / 1000.})),
                "rolled_back_to": sv.watch.rolled_back_to,
                "started": self.server_started,
                "log": sv.log,
            })),
            "hidden": self.hidden,
            "window": self.window_id,
            "sessions": self.sessions.iter().map(|s| json!({"id": s.id, "name": s.name, "spaces": s.spaces})).collect::<Vec<_>>(),
            "session": self.session_id,
            "active": self.space_id,
            "spaces": self.spaces.iter().map(|s| json!({"id": s.id, "name": s.name, "dirs": s.dirs, "status": s.status, "panes": leaves_of(&s.root).iter().map(|l| l.id.clone()).collect::<Vec<_>>(),
                "popped": s.popped.iter().flat_map(leaves_of).map(|l| l.id.clone()).collect::<Vec<_>>(), "backgrounded": s.backgrounded.iter().flat_map(leaves_of).map(|l| l.id.clone()).collect::<Vec<_>>(),
                // The ranks of the agent marks its tab draws, the tray's and popped panes' among them.
                "marks": status::agent_statuses(s, &self.status_dots, status::AGENT_DOT_LIMIT).0.iter().map(wheel_gpui_core::status::rank).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "conversations": self.conversations_json(),
            "grid_drop_highlight": self.grid_drop_highlight().map(|h| json!([h.x, h.y, h.w, h.h])),
            "focus_key": self.focus.current,
            "panes": panes,
            "perms": self.perms,
            "procs": procs,
            "processes_card": self.procs.open.as_ref().map(|space| json!({"space": space, "filter": self.procs.filter, "chosen": self.procs.chosen, "rows": self.procs.rows(space).iter().map(|p| json!({"pid": p.pid, "name": p.name, "pane": p.pane, "cpu": p.cpu})).collect::<Vec<_>>()})),
            "toasts": self.toasts().iter().map(|t| json!({"id": t.id, "level": t.level.name(), "text": t.text, "actions": t.actions.iter().map(|a| a.title.as_ref()).collect::<Vec<_>>(), "pane": t.pane, "closable": t.closable})).collect::<Vec<_>>(),
            "toast_frames": self.toast_frames.borrow().iter().map(|(r, _)| json!([r.x, r.y, r.w, r.h])).collect::<Vec<_>>(),
            "palette": self.command_palette.as_ref().map(|p| json!({"open": true, "mode": p.mode.name(), "moving": p.moving_pane().map(|(pane, _)| pane), "query": p.query, "rows": p.visible_rows().iter().map(|r| r.id()).collect::<Vec<_>>(), "selected": p.selected, "folder_to_open": p.folder_to_open(), "choose_in_finder": p.is_browsing() && p.finder, "card": self.picker_card.as_ref().map(|(pane, _, r)| json!({"pane": pane, "rect": [r.x, r.y, r.w, r.h]}))})).unwrap_or(json!({"open": false})),
            "settings": self.settings_json(),
            "confirmation": self.confirmation.as_ref().map(|c| json!({"title": c.title, "message": c.message, "button": c.button, "rows": c.rows.iter().map(|(pane, line)| json!({"pane": pane, "line": line})).collect::<Vec<_>>(), "save": c.save, "anchor": c.anchor.map(|(x, y)| json!([x, y]))})),
            "shortcuts": {"open": self.shortcuts_open, "groups": if self.shortcuts_open { self.shortcut_sheet().iter().map(|(name, rows)| json!({"name": name,
                "rows": rows.iter().map(|r| json!({"id": r.id, "title": r.title, "keys": r.keys})).collect::<Vec<_>>()})).collect::<Vec<_>>() } else { vec![] }},
            "sidebar": self.sidebar_json(),
            "title": self.title_json(),
            "usage": self.usage_json(),
            "pairing": {"open": self.pairing.open},
            "keymap": self.all_actions().iter().map(|a| (a.id.clone(), json!(self.keymap.symbol(&a.id)))).collect::<serde_json::Map<_, _>>(),
            "actions_log": self.actions_log,
            "presses": self.presses,
            "log": self.toast_log,
            "quarantine": {"spaces": self.quarantine.spaces, "panes": self.quarantine.panes},
            "bridge": {"visible": native["visible"], "key_window": native["key_window"], "app_active": native["app_active"], "root_focused": native["root_focused"], "errors": native["errors"]},
        });
        out["window_server"] = json!(self.server());
        out["sound"] = self.sound_json();
        out["restart"] = json!({"phase": format!("{:?}", self.restart.phase()), "paused": self.paused(), "step": self.restart.step().map(|s| format!("{s:?}")), "steps": self.restart.steps().map(|(words, mark)| format!("{words}: {mark:?}"))});
        out["main_menu"] = crate::appkit::main_menu();
        out["toast_motion"] = self.toast_motion_json();
        out["toasts_hidden"] = json!(crate::toasts::hidden(&self.toasts()).map(|h| json!({"count": h.count, "label": h.label(), "level": h.level.name()})));
        out["toasts_all"] = json!(self.toasts_all);
        out["directory"] = json!(crate::directory::groups().iter().map(|g| json!({"server": g.key, "id": g.id, "name": g.name, "color": g.color, "platform": g.platform, "up": g.up, "restarting": g.restart.blocks(), "restart": format!("{:?}", g.restart.phase()), "update": g.update, "failed": g.failed, "unpaired": g.unpaired, "behind": g.behind, "mark": self.host_mark(g).map(|m| m.words()), "sessions": g.sessions.iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>()})).collect::<Vec<_>>());
        out["link_opacity"] = json!(self.link_opacity());
                out["modes"] = self.modes_json();
        out["last_link"] = json!(self.links.last);
        out["link_cards"] = json!({"drawn": self.links.cards.get().0, "unplaced": self.links.cards.get().1});
        out["link_settings"] = json!(self.links.settings.iter().map(|(space, l)| json!({"space": space, "open_os": l.open_os, "modifier": format!("{:?}", l.modifier)})).collect::<Vec<_>>());
        out["link_hover"] = json!(self.links.hover.as_ref().map(|h| {
            let card = self.card_rect(h).map(|r| [f32::from(r.origin.x), f32::from(r.origin.y), f32::from(r.size.width), f32::from(r.size.height)]);
            let file = matches!(crate::chat_links::Target::from_address(&h.address), Some(crate::chat_links::Target::File { .. }));
            let buttons: Vec<&str> = if file { self.card_buttons().into_iter().map(|b| b.0).collect() } else { vec![] };
            json!({"agent": h.agent, "row": h.row, "block": h.block, "address": h.address, "card": card, "text": super::links::card_text(&h.address), "buttons": buttons})
        }));
        out["links"] = json!({"generation": self.links.generation(), "relinked": self.links.relinked.get(), "remeasured": self.links.remeasured.get(), "asked": self.links.asked, "sweeps": self.links.sweeps});
        out["card_views"] = self.card_views_json();
        out["fields"] = self.fields_json();
        out["agent_list"] = crate::directory::agents().iter().map(|a| json!({"server": a.server, "server_name": a.server_name, "pane": a.row.pane, "space": a.row.space, "label": a.row.label(), "status": a.row.status.as_ref().map(wheel_gpui_core::status::rank), "needs_you": a.row.needs_you()})).collect::<Vec<_>>().into();
        out["chat_images"] = self.images.json(|agent| self.chat_type(agent).image_max_height);
        out["chat_diagrams"] = self.diagrams.json();
        out["code_wraps"] = self.wraps.json();
        out["chat_maths"] = self.diagrams.formulas.json();
        out["chat_lightbox"] = self.diagrams.lightbox.json();
        out["chat_charts"] = self.charts.json();
        // Each drawn reply text and where it starts, and what Cmd+C would copy.
        out["chat_texts"] = self.drawn.borrow().iter().filter(|d| d.kind == "reply").filter_map(|d| {
            let at = d.layout.position_for_index(0)?;
            Some(json!({"row": d.row, "text": d.text, "at": [f32::from(at.x) + 1., f32::from(at.y + d.layout.line_height() / 2.)]}))
        }).collect::<Vec<_>>().into();
        out["selected_text"] = json!(self.selected_text());
        // The text of the tooltip painted since the last read.
        out["tooltip"] = json!(crate::tooltip::take_shown());
        // Each drawn timestamp: what hovering it says, and the middle of its first character.
        out["chat_times"] = self.drawn.borrow().iter().flat_map(|d| wheel_views::chat::hover_times(&d.text).into_iter().filter_map(move |(r, says)| {
            let at = d.layout.position_for_index(r.start)?;
            Some(json!({"agent": d.agent, "row": d.row, "kind": d.kind, "written": &d.text[r], "says": says, "at": [f32::from(at.x) + 3., f32::from(at.y + d.layout.line_height() / 2.)]}))
        })).collect::<Vec<_>>().into();
        // The plugin panes each folder's empty panes offer, as `<plugin>/<pane>` (the buttons' own list), and each plugin pane's header error.
        out["plugins"] = self.plugin_packages.iter().map(|(space, list)| (space.clone(), serde_json::json!(list.iter().flat_map(|p| p.panes.iter().map(move |pane| format!("{}/{}", p.id, pane.id))).collect::<Vec<_>>()))).collect::<serde_json::Map<_, _>>().into();
        out["plugin_errors"] = self.spaces.all().filter(|l| l.kind == "plugin" && self.plugins.contains_key(&l.id)).map(|l| (l.id.clone(), json!(self.plugin_error(l)))).collect::<serde_json::Map<_, _>>().into();
        // The popped cards, bottom first, in window coordinates.
        out["cards"] = layers.iter().filter_map(|l| l.card.as_ref()).map(|c| json!({"panes": c.panes, "frame": [c.frame.x, c.frame.y, c.frame.w, c.frame.h], "grip": [c.grip.x, c.grip.y, c.grip.w, c.grip.h], "strip": c.strip.map(|r| [r.x, r.y, r.w, r.h])})).collect();
        out["tray"] = self.tray_json();
        out["pane_info"] = self.pane_info_json();
        out["pane_menu"] = json!(self.pane_menu.as_ref().map(|(pane, x, y, level)| json!({"pane": pane, "at": [x, y], "level": level, "items": self.header_menu(pane, *level).iter().map(|i| i.id.clone()).collect::<Vec<_>>(), "lines": crate::menu::lines(&self.header_menu(pane, *level)), "sub": self.menu_sub, "bounds": self.pane_menu_bounds().map(|r| [r.x, r.y, r.w, r.h])})));
        out["frames"] = json!(self.frames);
        // The turning arcs the window's layers show, and those the last snapshot drew, `[x, y, w, h]` in device pixels.
        out["spinners"] = json!({"layers": gpui_macos::shown_spinners(), "snapshot": gpui_macos::imaged_spinners()});
        out["shimmers"] = json!({"layers": gpui_macos::shown_shimmers(), "snapshot": gpui_macos::imaged_shimmers()});
        out["header_layout"] = self.header_layout.borrow().choices_json();
        out["builtins"] = self.builtins_json();
        out["grid_motion"] = self.motion_json();
        out["focus_ring"] = self.ring_json();
        out["live_resize"] = json!(self.terms.hold.live_resize());
        out["card_drag"] = json!(self.card_drag.as_ref().map(|d| json!({"pane": d.pane, "resize": d.resize, "delta": [d.delta.0, d.delta.1],
            "edge": self.card_hot_edge().map(|e| crate::grid_drop::Zone::Edge(e).label())})));
        out["space_menu"] = json!(self.space_menu.as_ref().map(|(space, x, y)| json!({"space": space, "at": [x, y], "lines": crate::menu::lines(&self.space_menu_items(space)), "sub": self.menu_sub})));
        out["edge_bar"] = json!(self.edge_bar().map(|b| [b.x, b.y, b.w, b.h]));
        out["composer_errors"] = json!(self.spaces.all().filter_map(|l| l.agent.as_ref()).filter_map(|a| Some((a, self.composer_errors.get(&self.keys.of(a))?))).collect::<HashMap<_, _>>());
        out["message_menu"] = self.message_menu_json();
        out["link_menu"] = self.link_menu_json();
        out["opened_files"] = self.files.opened.json();
        out["chat_lines"] = self.chat_lines_json();
        out["reply_ends"] = json!(self.columns.iter().map(|(a, c)| (a.clone(), json!(c.reply_ends))).collect::<serde_json::Map<_, _>>());
        let (d, v) = (&self.speech.dictation, &self.speech.voice);
        let last_user = self.voice.as_ref().and_then(|s| self.transcripts.get(&s.agent)).and_then(|t| t.rows.iter().rev().find_map(|r| match &r.kind {
            crate::transcript::Kind::User { text, .. } => Some(text.clone()),
            _ => None,
        }));
        out["voice"] = json!({"phase": v.phase.name(), "word": crate::voice::look(v).word, "cue": v.cue(), "owner": v.owner.as_ref().map(|o| json!({"window": o.window, "agent": o.agent})), "muted": v.muted, "level": v.level,
            "said": v.said.as_ref().map(|s| json!({"agent": s.owner.agent, "text": s.text, "id": s.id})), "caption": v.caption, "heard": v.heard, "problem": v.problem, "reply_waiting": v.reply_waiting(),
            "session": self.voice.as_ref().map(|s| json!({"agent": s.agent, "pane": s.pane, "place": self.voice_place().map(|(_, p)| if p == crate::voice::Place::Floating { "floating" } else { "docked" }), "holder": s.holder, "sent": s.sent})), "last_user": last_user});
        out["dictation"] = json!({"phase": d.phase.name(), "owner": d.owner, "window": d.window, "problem": d.problem, "problem_owner": d.problem_owner,
            "heard": d.heard.as_ref().map(|h| json!({"owner": h.owner, "window": h.window, "text": h.text, "id": h.id})),
            "settled": d.live.settled, "open": d.live.open, "levels": d.live.levels.len(), "seconds": d.live.seconds,
            "model_on_disk": self.speech.manage.chosen.on_disk(&crate::speech_models::root())});
        let (m, root) = (&self.speech.manage, crate::speech_models::root());
        out["speech_voice"] = json!({"picked": self.speech.manage.picked_voice().map(|v| v.id.clone()), "language": self.speech.manage.language, "menu": self.settings_menu.built,
            "voices": self.speech.manage.voices.iter().map(|v| json!({"id": v.id, "name": v.name, "detail": v.detail(&self.speech.manage.language)})).collect::<Vec<_>>()});
        out["speech_narrator"] = json!(["claude", "codex"].iter().filter_map(|a| self.settings.setting(&format!("agent.{a}.voice_model")))
            .map(|s| json!({"key": s.key, "value": s.value, "default": s.default, "choices": s.choices})).collect::<Vec<_>>());
        out["speech_models"] = json!({"chosen": m.chosen.folder, "offered": m.offered.map(|o| o.folder), "problem": m.problem,
            "downloading": m.downloading.map(|(d, f)| json!({"model": d.folder, "fraction": f})),
            "models": crate::speech_models::ALL.iter().map(|x| json!({"folder": x.folder, "name": x.name, "size": x.size(), "source": x.source, "dir": x.dir(&root), "on_disk": x.on_disk(&root)})).collect::<Vec<_>>()});
        out
    }

    /// What `agent`'s `[chat.footer]` and `[chat.header]` commands drew (ADR-0035): each zone's
    /// lines as plain text and the rect it took, with the composer's rect, so a check sees the
    /// composer stay put whatever the footer printed, and the composer's hint, placeholder and
    /// snippet buttons with their rects, and the texts and rect of the footer's items or plugin pane (`page`). A zone not filled by a command is null.
    fn zones_json(&self, agent: &str) -> Value {
        let rect = |id: &str| self.control_bounds(agent, id).map(|(x, y, w, h)| json!({ "x": x, "y": y, "w": w, "h": h }));
        let zone = |header: bool, id: &str| self.zone_lines(agent, header).map(|lines| json!({
            "lines": lines.iter().map(|runs| runs.iter().map(|r| r.text.as_str()).collect::<String>()).collect::<Vec<_>>(),
            "coloured": lines.iter().flatten().filter(|r| r.fg.is_some()).count(),
            "rect": rect(id),
        }));
        let look = self.composer_look_for(self.space_id.as_deref());
        let snippets: Vec<Value> = look.snippets.iter().map(|s| json!({ "label": s.label, "rect": rect(&format!("snippet:{}", s.label)) })).collect();
        let texts = self.footer_texts(agent);
        let page = (!texts.is_empty()).then(|| json!({ "texts": texts, "rect": rect("footer:page") }));
        json!({ "footer": zone(false, "footer:zone"), "page": page, "header": zone(true, "header:zone"), "composer": rect("composer"), "voice": rect("voice"), "hint": look.hint, "placeholder": look.placeholder, "snippets": snippets })
    }
}

/// The drop target a `/spacedrag` hover names; `me` is the window answering.
fn debug_space_target(text: &str, me: &str) -> Option<crate::sidebar::SpaceDropTarget> {
    use crate::sidebar::SpaceDropTarget as T;
    let parts: Vec<&str> = text.split(':').collect();
    Some(match parts[..] {
        ["window"] => T::Window(me.to_owned()),
        ["desktop"] => T::Desktop,
        ["sidebar", index] => T::Sidebar { window: me.to_owned(), session: None, index: index.parse().ok()? },
        ["session", session, index] => T::Sidebar { window: me.to_owned(), session: Some(session.to_owned()), index: index.parse().ok()? },
        ["window", window] => T::Window(window.to_owned()),
        ["sidebar", window, index] => T::Sidebar { window: window.to_owned(), session: None, index: index.parse().ok()? },
        ["card", session, index] => T::Card { session: session.to_owned(), index: index.parse().ok()? },
        _ => return None,
    })
}
