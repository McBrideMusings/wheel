//! Closing, and the menus that close: a close asks wheeld what is running (`pane_running`) and
//! warns only then, in a popover under what was pressed; a title-row tab's and a picker session's
//! right-click menus.

use wheel_proto::{ClientMsg, PaneStatus, RunningPane, ServerMsg};

use super::commands::{capitalized, Confirmation, Pending};
use super::*;
use crate::{menu::MenuItem, sidebar};

/// A step waiting on wheeld's answer about what it would stop.
pub struct Asking {
    req: u64,
    panes: Vec<String>,
    title: String,
    button: String,
    run: Pending,
    /// Files panes holding unsaved edits the step would drop, with the line each reads.
    unsaved: Vec<(String, String)>,
}

/// The name a running row reads.
fn running_name(r: &RunningPane) -> String {
    match (r.agent, r.name.as_str()) {
        (true, "claude") => "Claude Code".into(),
        (true, other) => capitalized(other),
        (false, other) => other.to_owned(),
    }
}

pub(super) fn running_line(r: &RunningPane) -> String {
    format!("{} is still {}", running_name(r), if r.working { "working" } else { "running" })
}

impl Client {
    /// Run `run`, which stops whatever `panes` run: at once when wheeld says nothing is running,
    /// else after the person's yes.
    pub(super) fn ask_ending(&mut self, panes: Vec<String>, title: &str, button: &str, run: Pending) {
        let unsaved = self.files_unsaved(&panes);
        let at_risk: Vec<String> = panes.into_iter().filter(|p| self.leaf(p).is_none_or(|l| matches!(l.kind.as_str(), "terminal" | "agent"))).collect();
        let asking = Asking { req: 0, panes: at_risk, title: title.to_owned(), button: button.to_owned(), run, unsaved };
        if asking.panes.is_empty() {
            self.asking = None;
            return self.ask_with(asking, vec![], String::new());
        }
        if self.link != Link::Up || !self.server_has("pane_running") {
            return self.ask_blind(asking);
        }
        let req = self.req();
        self.log(format!("close: asking what {} runs (req {req})", asking.panes.join(" ")));
        self.send(&ClientMsg::PaneRunning { req: Some(req), panes: asking.panes.clone() });
        self.asking = Some(Asking { req, ..asking });
    }

    /// wheeld cannot say what runs, so a terminal or an agent is asked about.
    fn ask_blind(&mut self, a: Asking) {
        self.ask_with(a, vec![], "Whatever its terminals and agents are running stops.".into());
    }

    /// Ask about `running` and the unsaved edits, or run the step at once when there is neither.
    /// With only unsaved edits to lose, the step's button reads Don't Save, beside Save.
    fn ask_with(&mut self, a: Asking, running: Vec<(String, String)>, message: String) {
        if running.is_empty() && a.unsaved.is_empty() && message.is_empty() {
            return self.run_pending(a.run);
        }
        let anchor = self.close_anchor(&a.panes.iter().chain(a.unsaved.iter().map(|(p, _)| p)).cloned().collect::<Vec<_>>(), &a.run);
        let button = if running.is_empty() && message.is_empty() { "Don't Save".to_owned() } else { a.button };
        let save = a.unsaved.iter().map(|(p, _)| p.clone()).collect();
        let rows = a.unsaved.into_iter().chain(running).collect();
        // Past this point the step runs only on the person's yes.
        let run = match a.run {
            Pending::MovePane(pane, dir, _) => Pending::MovePane(pane, dir, true),
            run => run,
        };
        self.confirmation = Some(Confirmation { title: a.title, message, button, run, rows, anchor, save });
        self.sync_overlay();
    }

    pub(super) fn on_close_reply(&mut self, message: &ServerMsg) -> bool {
        let waiting = self.asking.as_ref().map(|a| a.req);
        match message {
            ServerMsg::PanesRunning { req, running } if waiting == Some(*req) => {
                let Some(a) = self.asking.take() else { return true };
                self.log(format!("close: {} running (req {req})", running.len()));
                let rows: Vec<(String, String)> = running.iter().map(|r| (r.pane.clone(), running_line(r))).collect();
                self.ask_with(a, rows, String::new());
                true
            }
            ServerMsg::Error { req: Some(req), message, .. } if waiting == Some(*req) => {
                self.log(format!("close: wheeld did not say what runs: {message}"));
                if let Some(a) = self.asking.take() {
                    self.ask_blind(a);
                }
                true
            }
            _ => false,
        }
    }

    /// Where the popover points: a step on one pane of the shown space under that pane's title
    /// line, any other under the tab of the space holding the first pane; none (centred) when
    /// neither is drawn.
    fn close_anchor(&self, panes: &[String], run: &Pending) -> Option<(f32, f32)> {
        let first = panes.first()?;
        let space = self.space_holding(first)?.id.clone();
        let tab = self.header_chips().into_iter().find(|c| c.hit == header::Hit::Tab(space.clone())).map(|c| {
            // A tab's close points at its ×, as Rex's does.
            let x = if matches!(run, Pending::CloseSpace(_)) { header::tab_close(c.rect) } else { c.rect };
            (x.x + x.w / 2., c.rect.y + c.rect.h + 4.)
        });
        let pane = self.layers().iter().flat_map(|l| &l.leaves).find(|p| &p.leaf.id == first).map(|p| (p.rect.x + p.rect.w / 2., p.rect.y + 34.));
        let one_pane = matches!(run, Pending::ClosePane(_) | Pending::SetKind(..) | Pending::StartAgent(..) | Pending::MovePane(..));
        if one_pane && self.space_id.as_deref() == Some(space.as_str()) { pane.or(tab) } else { tab.or(pane) }
    }

    /// A row of the popover: show the pane it names, and drop the question.
    pub fn show_running(&mut self, pane: &str) {
        self.answer_confirmation(false);
        if let Some(space) = self.space_holding(pane).map(|s| s.id.clone()) {
            self.select_space(&space);
            self.focus_pane(pane);
        }
    }

    // Menus

    /// The items of a menu keyed `tab:<space>`, `tabmove:<space>` or `session:<host>:<id>`.
    pub(super) fn keyed_menu_items(&self, kind: &str, target: &str) -> Vec<MenuItem> {
        let sessions: Vec<(String, String)> = self.sessions.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
        let home = crate::windows::session_holding(&self.sessions, target);
        match kind {
            "tab" => {
                let Some(space) = self.spaces.iter().find(|s| s.id == target) else { return vec![] };
                let done = space.all().any(|l| matches!(l.status, Some(PaneStatus::Done)));
                sidebar::tab_menu(target, home.map_or(&[][..], |s| s.spaces.as_slice()), space.muted, done && self.server_has("space_read"), self.server_has("space_push"))
            }
            "tabmove" => sidebar::tab_move_menu(home.map(|s| s.id.as_str()), &sessions),
            "session" => {
                let Some((host, id)) = target.split_once(':') else { return vec![] };
                let (ids, up): (Vec<String>, bool) = if host == self.server() {
                    (self.sessions.iter().map(|s| s.id.clone()).collect(), self.link == Link::Up)
                } else {
                    crate::directory::groups().iter().find(|g| g.key == host).map_or((vec![], false), |g| (g.sessions.iter().map(|(id, _)| id.clone()).collect(), g.up))
                };
                ids.iter().position(|s| s == id).map_or_else(Vec::new, |i| sidebar::session_menu(i, ids.len(), up))
            }
            "host" if target != crate::daemon::LOCAL => {
                let groups = crate::directory::groups();
                let group = groups.iter().find(|g| g.key == target);
                sidebar::host_menu(group.and_then(|g| g.update), group.is_some_and(|g| g.up), group.is_some_and(|g| g.restart.blocks()))
            }
            _ => vec![],
        }
    }

    /// Run an item of a keyed menu; the menu is closed already.
    pub(super) fn run_keyed_menu(&mut self, id: &str, kind: &str, target: &str, at: (f32, f32), cx: &mut App) {
        match (kind, id) {
            ("tab", "rename") => self.begin_rename(target),
            ("tab", "push") => {
                let Some(muted) = self.spaces.iter().find(|s| s.id == target).map(|s| s.muted) else { return };
                let space = target.to_owned();
                self.send_layout(|req| ClientMsg::SpacePush { req: Some(req), space, on: muted });
            }
            ("tab", "read") => {
                let space = target.to_owned();
                self.send_layout(|req| ClientMsg::SpaceRead { req: Some(req), space });
            }
            ("tab", "move") => self.open_space_menu(&format!("tabmove:{target}"), at.0, at.1),
            ("tab", "left" | "right") => self.move_space_step(target, id == "left"),
            ("tab", "close") => self.run_space_menu(id, target, cx),
            ("tabmove", _) => self.run_space_menu(id, target, cx),
            ("session", _) => {
                let Some((host, session)) = target.split_once(':') else { return };
                self.run_session_menu(id, host.to_owned(), session.to_owned());
            }
            ("host", "update") => {
                self.close_title_menu();
                crate::directory::ask(crate::directory::Ask::Update { window: self.window_id().to_owned(), server: target.to_owned() });
            }
            ("host", "remove") => {
                self.close_title_menu();
                crate::directory::ask(crate::directory::Ask::Remove { server: target.to_owned() });
            }
            _ => self.log(format!("menu {kind}:{target}: no item {id}")),
        }
    }

    pub(super) fn run_session_menu(&mut self, id: &str, host: String, session: String) {
        if host != self.server() {
            if matches!(id, "up" | "down") {
                crate::directory::ask(crate::directory::Ask::Reorder { server: host, session, up: id == "up" });
                return;
            }
            // The rest needs the session's tabs here: the window switches to it, then runs the item.
            self.close_title_menu();
            self.win.after_switch = Some((host.clone(), session.clone(), id.to_owned()));
            crate::directory::ask(crate::directory::Ask::Switch { window: self.window_id.clone(), server: host, session });
            return;
        }
        match id {
            "up" | "down" => {
                let Some(i) = self.sessions.iter().position(|s| s.id == session) else { return };
                let index = if id == "up" { i.saturating_sub(1) } else { i + 1 };
                self.send_layout(|req| ClientMsg::SessionReorder { req: Some(req), session, index });
            }
            "new-tab" => {
                self.close_title_menu();
                let dir = self.focused_dir();
                self.select_session(&session);
                self.create_space_in(dir.as_deref());
            }
            "rename" => {
                self.close_title_menu();
                self.begin_session_rename(&session);
            }
            "close" => {
                self.close_title_menu();
                self.ask_close_session(&session);
            }
            _ => {}
        }
    }

    /// The item a session menu left for after the window reached the session's host.
    pub(super) fn run_after_switch(&mut self) {
        let Some((host, session, _)) = &self.win.after_switch else { return };
        if host != self.server() || self.link != Link::Up {
            return;
        }
        // The host has said what it holds: a session it no longer lists takes the item with it.
        let held = self.sessions.iter().any(|s| &s.id == session);
        if let Some((host, session, id)) = self.win.after_switch.take()
            && held
        {
            self.run_session_menu(&id, host, session);
        }
    }

    pub(super) fn ask_close_session(&mut self, id: &str) {
        let Some(session) = self.sessions.iter().find(|s| s.id == id) else { return };
        let panes = crate::layout::panes_in(&self.spaces, &session.spaces);
        self.ask_ending(panes, "Did you mean to close this session?", "Close Session", Pending::CloseSession(id.to_owned()));
    }

    /// The folder a new session's first tab opens at: the focused pane's, else home.
    pub(super) fn new_session_dir(&self) -> String {
        self.focused_dir().unwrap_or_else(|| "~".to_owned())
    }
    /// The directory the focused pane holds; None with no pane focused or one with no directory.
    pub(super) fn focused_dir(&self) -> Option<String> {
        let pane = self.focus.current.as_deref()?;
        self.spaces.iter().find_map(|s| s.pane_dir(pane)).map(str::to_owned)
    }
}
