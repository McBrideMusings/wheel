//! The notices over the window (Toasts.swift): one shape for every notice, a stack of at most
//! three at the bottom right with a count of the rest, and the order they come in. The model is pure; `view/toasts.rs`
//! draws it.
use crate::restart::{Mark, Phase, Restart};
use std::borrow::Cow;
use wheel_proto::{NoticeLevel, ToastButton};

/// How a notice reads: green for news, orange for a warning, red for an error. Ordered by weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Notice,
    Warning,
    Error,
}

impl Level {
    pub fn of(level: &NoticeLevel) -> Self {
        match level {
            NoticeLevel::Notice => Level::Notice,
            NoticeLevel::Warning => Level::Warning,
            NoticeLevel::Error => Level::Error,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Level::Notice => "notice",
            Level::Warning => "warning",
            Level::Error => "error",
        }
    }
    /// The badge's colour (SwiftUI's green, orange and red).
    pub fn colour(self) -> u32 {
        match self {
            Level::Notice => 0x30d158,
            Level::Warning => 0xff9f0a,
            Level::Error => 0xff453a,
        }
    }
    /// The badge's glyph, standing in for the SF Symbol.
    pub fn symbol(self) -> &'static str {
        match self {
            Level::Notice => "✓",
            Level::Warning => "!",
            Level::Error => "×",
        }
    }
}

/// What a button on a notice does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Start the installed app and quit this one.
    Relaunch,
    /// Stop wheeld and start it again from what is installed (`crate::server::Control`).
    RestartServer,
    /// Keep the earlier server version from running after a wheeld that never answered again.
    CancelRollback,
    FocusPane(String),
    ClosePane(String),
    /// Run a command button of the toast `toast` on the wheeld that sent it.
    Run { toast: String, label: String, command: String, dir: Option<String>, pane: Option<String> },
    /// Replace the Mac's copy of a remote file (by its path here), whose save its host refused,
    /// with the host's version.
    TakeHostCopy(String),
    /// Restart this server again after a restart that failed.
    RetryRestart(String),
    /// Write the Mac's copy (by its path here), whose save its host refused, over the host's file.
    KeepMacCopy(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub id: Cow<'static, str>,
    pub title: Cow<'static, str>,
    pub act: Act,
}

/// What closing a notice does besides hiding it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dismiss {
    /// Drop it from the posted list.
    Posted,
    /// Forget this server's failed restart.
    Restart(String),
    /// Remember the installed stamp, so the same install is not offered again.
    ClientUpdate(u64),
    /// Remember what the notice was about (`crate::server::banner_key`), so the same server is not offered again.
    ServerUpdate(String),
    /// Forget which version the server was rolled back to.
    RolledBack,
    /// Take the agent's notice down on every client (`agent_notice_dismiss`), then drop it.
    AgentNotice(String),
    /// Forget the last layout error.
    LayoutError,
}

/// The one shape of every notice: a message, buttons for what can be done about it, a close
/// button unless it clears itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub id: String,
    pub level: Level,
    pub text: String,
    pub actions: Vec<Action>,
    /// The pane the notice is about, which Focus pane and Close pane act on.
    pub pane: Option<String>,
    /// The buttons its sender asked for; `stack` makes them `actions`.
    pub buttons: Vec<ToastButton>,
    pub dismiss: Dismiss,
    pub closable: bool,
    /// A bar that empties from `from` to `deadline` (unix ms): the rollback's countdown.
    pub countdown: Option<(u64, u64)>,
    /// A restart's three steps, drawn as dots after the text.
    pub steps: Vec<(&'static str, Mark)>,
    /// The copy icon.
    pub copy: bool,
    /// The notice this one turns into rather than sits beside: the update offer and this window's
    /// restart share one.
    pub shared: Option<&'static str>,
}

/// The slot of this window's server: its update offer, then its restart.
const OWN_SERVER: &str = "own-server";

impl Toast {
    pub fn posted(id: String, level: Level, text: String, pane: Option<String>) -> Self {
        Toast { pane, ..Toast::notice(&id, level, text, Dismiss::Posted, true) }
    }
    /// A posted notice about `pane` that offers to show or close it: wheeld's own refusals.
    fn pane_buttons() -> Vec<ToastButton> {
        vec![ToastButton::Focus, ToastButton::Close]
    }
    pub fn about_pane(mut self) -> Self {
        self.buttons = Self::pane_buttons();
        self
    }
    /// A notice about nothing in particular: no pane, no buttons, no countdown.
    fn notice(id: &str, level: Level, text: impl Into<String>, dismiss: Dismiss, closable: bool) -> Self {
        Toast { id: id.into(), level, text: text.into(), actions: vec![], pane: None, buttons: vec![], dismiss, closable, countdown: None, steps: vec![], copy: true, shared: None }
    }
    /// A short message with no button sits on one line, as a pill; a restart and the update offer
    /// before it always do. Anything with buttons is a card, the buttons under the message.
    pub fn compact(&self) -> bool {
        !self.copy || (self.countdown.is_none() && self.text.chars().count() <= 60 && self.actions.is_empty())
    }
    /// What keeps a notice one object on screen while it changes.
    pub fn slot(&self) -> &str {
        self.shared.unwrap_or(&self.id)
    }
    /// What the pill shows; a change rolls it over.
    pub fn face(&self) -> (&str, Level, &[Action], &[(&'static str, Mark)], bool) {
        (&self.text, self.level, &self.actions, &self.steps, self.closable)
    }
}

/// The most notices on screen at once; the newest wait behind them, counted by `Hidden`.
pub const LIMIT: usize = 3;

/// The notices past `LIMIT`, summed up in the pill on top of the stack, so none waits unseen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hidden {
    pub count: usize,
    pub errors: usize,
    pub warnings: usize,
    /// The heaviest level among them: the pill's colour.
    pub level: Level,
}

impl Hidden {
    /// What the pill says while they are hidden: "+2 more", "+3 more · 1 error, 1 warning".
    pub fn label(&self) -> String {
        let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
        let mut kinds = vec![];
        if self.errors > 0 {
            kinds.push(plural(self.errors, "error"));
        }
        if self.warnings > 0 {
            kinds.push(plural(self.warnings, "warning"));
        }
        if kinds.is_empty() { format!("+{} more", self.count) } else { format!("+{} more · {}", self.count, kinds.join(", ")) }
    }
}

/// The notices of `list` past `LIMIT`, or none when every one fits.
pub fn hidden(list: &[Toast]) -> Option<Hidden> {
    let rest = list.get(LIMIT..).filter(|r| !r.is_empty())?;
    let count = |level| rest.iter().filter(|t| t.level == level).count();
    Some(Hidden { count: rest.len(), errors: count(Level::Error), warnings: count(Level::Warning), level: rest.iter().map(|t| t.level).max()? })
}

/// What the stack is built from, beyond what was posted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    /// The executable on disk is newer than the one running: its stamp (unix seconds).
    pub client_installed: Option<u64>,
    /// The stamp whose notice was closed.
    pub client_update_dismissed: Option<u64>,
    /// A restart waits (an older protocol, or a running source that is not the bundled one):
    /// what it is about (`crate::server::banner_key`).
    pub server_updated: Option<String>,
    /// The key whose notice was closed.
    pub server_update_dismissed: Option<String>,
    /// The client has commands to restart wheeld with: the notice gets Restart Server.
    pub server_restart_available: bool,
    /// The earlier version that runs when the countdown ends, unless cancelled.
    pub rollback_offer: Option<crate::server::Offer>,
    /// The version wheeld was rolled back to, while connected, until closed.
    pub rolled_back_to: Option<String>,
    /// wheeld is unreachable for this reason and no restart is expected.
    pub unreachable: Option<String>,
    /// Every restart this window shows: its own server's, and one it asked for.
    pub restarts: Vec<Restarting>,
    /// wheeld's last refusal of a layout op this window sent.
    pub layout_error: Option<String>,
}

/// One server's restart as a window's notice shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restarting {
    pub server: String,
    /// The server's name, for one this window does not show.
    pub name: Option<String>,
    pub restart: Restart,
    /// Restart Server can be run on it now.
    pub can_retry: bool,
}

fn restart_notice(r: &Restarting) -> Toast {
    let of = |own: &str, named: &str| r.name.as_ref().map_or_else(|| own.to_owned(), |name| named.replace("{}", name));
    let (level, text) = match r.restart.phase() {
        Phase::Back => (Level::Notice, of("Server restarted", "{} restarted")),
        Phase::Failed if r.restart.kept_old() => (Level::Warning, of("Server kept its old version", "{} kept its old version")),
        Phase::Failed if !r.restart.blocks() => (Level::Warning, of("Server did not restart", "{} did not restart")),
        Phase::Failed => (Level::Warning, of("Server did not come back", "{} did not come back")),
        _ => {
            let step = r.restart.steps().into_iter().find(|(_, mark)| *mark == Mark::Now).map_or("Restarting server", |(words, _)| words);
            (Level::Notice, of(step, &format!("{{}}: {step}")))
        }
    };
    // A failure with the server answering can be closed; the panes under a server that is gone stay dark.
    let closable = r.restart.phase() == Phase::Failed && !r.restart.blocks();
    let mut toast = Toast::notice(&format!("restart:{}", r.server), level, text, Dismiss::Restart(r.server.clone()), closable);
    (toast.copy, toast.shared) = (false, r.name.is_none().then_some(OWN_SERVER));
    if r.restart.phase() != Phase::Back {
        toast.steps = r.restart.steps().to_vec();
    }
    // A rolled-back update has no newer version left to run.
    if r.restart.phase() == Phase::Failed && !r.restart.kept_old() && r.can_retry {
        toast.actions = vec![Action { id: "retry".into(), title: "Retry".into(), act: Act::RetryRestart(r.server.clone()) }];
    }
    toast
}

/// Every notice now, in the order they stack from the top: the client update, the server update,
/// a rollback counting down or a lost connection, a rollback done, the daemon's last refusal,
/// then what was posted (`notify` toasts and agents' notices). A notice has its own buttons, then
/// those its sender asked for; the pane ones only while the pane exists.
pub fn stack(sources: &Sources, posted: &[Toast], pane_exists: impl Fn(&str) -> bool) -> Vec<Toast> {
    let mut list = vec![];
    if let Some(installed) = sources.client_installed
        && Some(installed) != sources.client_update_dismissed
    {
        list.push(Toast {
            actions: vec![Action { id: "relaunch".into(), title: "Relaunch Wheel".into(), act: Act::Relaunch }],
            ..Toast::notice("client-update", Level::Notice, "A newer Wheel is installed", Dismiss::ClientUpdate(installed), true)
        });
    }
    let restarting = sources.restarts.iter().any(|r| r.name.is_none());
    list.extend(sources.restarts.iter().map(restart_notice));
    if let Some(key) = &sources.server_updated
        && !restarting
        && Some(key) != sources.server_update_dismissed.as_ref()
    {
        list.push(Toast {
            actions: if sources.server_restart_available { vec![Action { id: "restart".into(), title: "Restart Server".into(), act: Act::RestartServer }] } else { vec![] },
            copy: false,
            shared: Some(OWN_SERVER),
            ..Toast::notice("server-update", Level::Notice, crate::server::UPDATED, Dismiss::ServerUpdate(key.clone()), true)
        });
    }
    if let Some(offer) = &sources.rollback_offer {
        list.push(Toast {
            actions: vec![Action { id: "cancel".into(), title: "Cancel".into(), act: Act::CancelRollback }],
            countdown: Some((offer.from, offer.deadline)),
            ..Toast::notice("rollback", Level::Warning, "Rolling back", Dismiss::Posted, false)
        });
    } else if let Some(reason) = sources.unreachable.as_ref().filter(|_| !restarting) {
        list.push(Toast::notice("unreachable", Level::Warning, format!("wheeld unreachable: {reason}. Retrying every 2 seconds."), Dismiss::Posted, false));
    }
    if let Some(target) = &sources.rolled_back_to {
        list.push(Toast::notice("rolled-back", Level::Notice, format!("Rolled back to {target}"), Dismiss::RolledBack, true));
    }
    if let Some(error) = &sources.layout_error {
        list.push(Toast { pane: pane_named(error), ..Toast::notice("layout-error", Level::Error, error.clone(), Dismiss::LayoutError, true) }.about_pane());
    }
    list.extend(posted.iter().cloned());
    for toast in &mut list {
        let pane = toast.pane.clone().filter(|p| pane_exists(p));
        for (ix, button) in toast.buttons.iter().enumerate() {
            let action = match (button, &pane) {
                (ToastButton::Focus, Some(pane)) => Action { id: "focus".into(), title: "Focus pane".into(), act: Act::FocusPane(pane.clone()) },
                (ToastButton::Close, Some(pane)) => Action { id: "close".into(), title: "Close pane".into(), act: Act::ClosePane(pane.clone()) },
                (ToastButton::Focus | ToastButton::Close, None) => continue,
                (ToastButton::Run { label, command, dir, pane }, _) => Action {
                    id: format!("run-{ix}").into(),
                    title: label.clone().into(),
                    act: Act::Run { toast: toast.id.clone(), label: label.clone(), command: command.clone(), dir: dir.clone(), pane: pane.clone() },
                },
            };
            toast.actions.push(action);
        }
    }
    list
}

/// The pane id a daemon message names, as in "agent w4653 in pane p4652 could not start".
pub fn pane_named(message: &str) -> Option<String> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut rest = message;
    while let Some(at) = rest.find("pane p") {
        let before_ok = !rest[..at].chars().next_back().is_some_and(is_word);
        let digits: String = rest[at + "pane p".len()..].chars().take_while(char::is_ascii_digit).collect();
        let after = rest[at + "pane p".len() + digits.len()..].chars().next();
        if before_ok && !digits.is_empty() && !after.is_some_and(is_word) {
            return Some(format!("p{digits}"));
        }
        rest = &rest[at + 1..];
    }
    None
}

/// Post `toast`, replacing one with the same id.
pub fn post(posted: &mut Vec<Toast>, toast: Toast) {
    posted.retain(|t| t.id != toast.id);
    posted.push(toast);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_pane_a_message_is_about() {
        assert_eq!(pane_named("agent w4653 in pane p4652 could not start").as_deref(), Some("p4652"));
        assert_eq!(pane_named("no such pane p9"), Some("p9".into()));
        assert_eq!(pane_named("the pane pX is odd"), None);
        assert_eq!(pane_named("airplane p12 lands"), None);
        assert_eq!(pane_named("pane p12b"), None);
    }

    #[test]
    fn stacks_in_order_with_the_buttons_asked_for() {
        let run = ToastButton::Run { label: "Open log".into(), command: "true".into(), dir: None, pane: None };
        let asked = Toast { buttons: vec![ToastButton::Focus, run], ..Toast::posted("notify:a".into(), Level::Notice, "hi".into(), Some("p1".into())) };
        let bare = Toast::posted("notify:b".into(), Level::Notice, "no buttons".into(), Some("p1".into()));
        let posted = vec![asked, bare];
        let sources = Sources { client_installed: Some(5), server_updated: Some("protocol 32".into()), server_restart_available: true, layout_error: Some("no such pane p7".into()), ..Sources::default() };
        let list = stack(&sources, &posted, |p| p == "p1");
        assert_eq!(list.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["client-update", "server-update", "layout-error", "notify:a", "notify:b"]);
        assert_eq!((list[1].text.as_str(), list[1].actions[0].title.as_ref()), ("The server was updated.", "Restart Server"));
        assert_eq!(list[2].pane.as_deref(), Some("p7"));
        assert!(list[2].actions.is_empty(), "a pane that is gone gets no buttons");
        assert_eq!(list[3].actions.iter().map(|a| a.title.as_ref()).collect::<Vec<_>>(), ["Focus pane", "Open log"]);
        assert!(!list[3].compact(), "buttons make a card");
        assert!(list[4].actions.is_empty() && list[4].compact(), "naming a pane adds no button");
        let dismissed = Sources { client_update_dismissed: Some(5), server_update_dismissed: Some("protocol 32".into()), ..sources };
        assert_eq!(stack(&dismissed, &[], |_| false).len(), 1);
    }

    #[test]
    fn a_server_update_without_commands_has_no_button() {
        let sources = Sources { server_updated: Some("abc".into()), ..Sources::default() };
        let list = stack(&sources, &[], |_| false);
        assert_eq!(list.len(), 1);
        assert!(list[0].actions.is_empty());
        assert!(list[0].compact(), "the bare notice is a pill");
    }

    #[test]
    fn a_rollback_counts_down_in_place_of_the_lost_connection() {
        let offer = crate::server::Offer { target: "v1".into(), from: 10, deadline: 20 };
        let sources = Sources { rollback_offer: Some(offer), unreachable: Some("refused".into()), rolled_back_to: Some("v0".into()), ..Sources::default() };
        let list = stack(&sources, &[], |_| false);
        assert_eq!(list.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["rollback", "rolled-back"]);
        assert_eq!((list[0].text.as_str(), list[0].actions[0].title.as_ref(), list[0].closable, list[0].countdown), ("Rolling back", "Cancel", false, Some((10, 20))));
        assert_eq!((list[1].text.as_str(), list[1].closable), ("Rolled back to v0", true));
        let down = Sources { unreachable: Some("refused".into()), ..Sources::default() };
        let list = stack(&down, &[], |_| false);
        assert_eq!((list[0].id.as_str(), list[0].text.as_str(), list[0].closable), ("unreachable", "wheeld unreachable: refused. Retrying every 2 seconds.", false));
    }

    #[test]
    fn a_restart_names_its_step_and_offers_retry_only_once_it_failed() {
        let mut restart = Restart::default();
        restart.begin(0, true, false);
        let of = |restart| Sources { restarts: vec![Restarting { server: "s".into(), name: Some("dev".into()), restart, can_retry: true }], unreachable: Some("refused".into()), ..Sources::default() };
        let list = stack(&of(restart), &[], |_| false);
        assert_eq!((list[0].text.as_str(), list[0].steps.len(), list[0].actions.len(), list[0].compact()), ("dev: Stop the old server", 3, 0, true));
        let mut refused = restart;
        refused.fail();
        let list = stack(&of(refused), &[], |_| false);
        assert_eq!((list[0].text.as_str(), list[0].closable), ("dev did not restart", true), "the server still answers");
        restart.down();
        restart.fail();
        let list = stack(&of(restart), &[], |_| false);
        assert_eq!((list[0].text.as_str(), list[0].actions[0].title.as_ref(), list[0].closable), ("dev did not come back", "Retry", false));
    }

    #[test]
    fn the_update_offer_and_this_servers_restart_are_one_pill() {
        let offer = stack(&Sources { server_updated: Some("k".into()), server_restart_available: true, ..Sources::default() }, &[], |_| false);
        let mut restart = Restart::default();
        restart.begin(0, true, false);
        let running = stack(&Sources { restarts: vec![Restarting { server: "local".into(), name: None, restart, can_retry: true }], ..Sources::default() }, &[], |_| false);
        assert_eq!(offer[0].slot(), running[0].slot());
        assert_eq!((running[0].text.as_str(), running[0].copy, offer[0].copy), ("Stop the old server", false, false));
    }

    #[test]
    fn counts_the_notices_past_the_limit() {
        let toast = |id: &str, level| Toast::posted(id.into(), level, id.into(), None);
        let mut list: Vec<Toast> = (0..LIMIT).map(|i| toast(&format!("n{i}"), Level::Notice)).collect();
        assert_eq!(hidden(&list), None, "a full stack hides nothing");
        list.push(toast("n3", Level::Notice));
        assert_eq!(hidden(&list).map(|h| (h.label(), h.level)), Some(("+1 more".into(), Level::Notice)));
        list.push(toast("e", Level::Error));
        list.push(toast("w", Level::Warning));
        list.push(toast("e2", Level::Error));
        let more = hidden(&list).unwrap();
        assert_eq!((more.count, more.level, more.label()), (4, Level::Error, "+4 more · 2 errors, 1 warning".into()));
    }

    #[test]
    fn posting_replaces_the_same_id() {
        let mut posted = vec![];
        post(&mut posted, Toast::posted("x".into(), Level::Notice, "one".into(), None));
        post(&mut posted, Toast::posted("y".into(), Level::Notice, "two".into(), None));
        post(&mut posted, Toast::posted("x".into(), Level::Error, "three".into(), None));
        assert_eq!(posted.iter().map(|t| (t.id.as_str(), t.text.as_str())).collect::<Vec<_>>(), [("y", "two"), ("x", "three")]);
    }
}
