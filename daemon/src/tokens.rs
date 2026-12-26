//! The narrower tokens wheeld hands out (ADR-0084). The token file's token is the person's: the
//! apps and a `wheel` command outside Wheel hold it. A process wheeld starts holds a child token,
//! which names the pane or plugin it was started for, and a browser that opened a page holds that
//! page's token, which opens that pane's addresses alone. Both are derived from the token file's
//! token, so neither is stored by wheeld and both outlive a re-exec.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use wheel_proto::{ClientMsg, ReportedStatus};

use crate::server::AppState;

const CHILD: &str = "child~";
const PAGE: &str = "page~";

/// What a child process was started for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Child {
    /// A pane's terminal, agent, page command or refresh.
    Pane(String),
    /// A plugin's backend.
    Plugin(String),
    /// A command that belongs to no pane: a hook, a strip, a stream.
    Other,
}

impl Child {
    fn parts(&self) -> (&'static str, &str) {
        match self {
            Child::Pane(id) => ("pane", id),
            Child::Plugin(id) => ("plugin", id),
            Child::Other => ("other", ""),
        }
    }

    pub(crate) fn token(&self, master: &str) -> String {
        let (kind, id) = self.parts();
        let body = format!("{kind}~{id}");
        format!("{CHILD}{body}~{}", mac(CHILD, &body, master))
    }

    /// The child `token` names, when this wheeld gave it out.
    pub(crate) fn of(token: &str, master: &str) -> Option<Child> {
        let body = signed(CHILD, token, master)?;
        match body.split_once('~')? {
            ("pane", id) => Some(Child::Pane(id.to_string())),
            ("plugin", id) => Some(Child::Plugin(id.to_string())),
            ("other", "") => Some(Child::Other),
            _ => None,
        }
    }

    /// The file `WHEEL_TOKEN_FILE` names for this child: beside `full`, the token file, since a
    /// backend keeps its own files in that folder.
    pub(crate) fn file(&self, full: &Path) -> PathBuf {
        let (kind, id) = self.parts();
        let mut name = full.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{kind}"));
        if !id.is_empty() {
            name.push(format!(".{id}"));
        }
        full.with_file_name(name)
    }

    /// Write this child's token file, unless it already holds the token.
    pub(crate) fn write(&self, full: &Path, master: &str) -> PathBuf {
        let path = self.file(full);
        let token = self.token(master);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(token.as_str()) {
            if let Err(e) = crate::private_file::write(&path, token.as_bytes()) {
                tracing::warn!(path = %path.display(), error = %e, "cannot write a child's token file; its wheel commands are refused");
            }
        }
        path
    }
}

/// The token a browser holds for page `pane`, bound to the paired device that opened it.
pub(crate) fn page(pane: &str, device: Option<&str>, master: &str) -> String {
    let body = format!("{}~{pane}", device.unwrap_or("-"));
    format!("{PAGE}{body}~{}", mac(PAGE, &body, master))
}

/// The device (None for this machine) of a page token this wheeld gave out for `pane`.
pub(crate) fn page_of<'a>(token: &'a str, pane: &str, master: &str) -> Option<Option<&'a str>> {
    let (device, named) = signed(PAGE, token, master)?.split_once('~')?;
    (named == pane).then_some((device != "-").then_some(device))
}

/// The body of a `<prefix><body>~<mac>` token whose mac is this wheeld's.
fn signed<'a>(prefix: &str, token: &'a str, master: &str) -> Option<&'a str> {
    let (body, given) = token.strip_prefix(prefix)?.rsplit_once('~')?;
    same(given, &mac(prefix, body, master)).then_some(body)
}

/// The secret goes last, so a digest cannot be extended into another message's.
fn mac(prefix: &str, body: &str, master: &str) -> String {
    Sha256::digest(format!("{prefix}{body}\0{master}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Equal strings, comparing every byte whatever the first difference.
pub(crate) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// The settings that let another device reach wheeld and be admitted.
fn admits_devices(key: &str) -> bool {
    key == crate::settings::TAILNET_ENABLED
}

/// The agent settings that decide which requests are asked of the person at all.
const PERMISSION_CONFIG: [&str; 4] = ["mode", "sandbox", "reviewer", "permissions"];

impl AppState {
    /// Remove the token files of panes no layout names: nothing runs in them.
    pub(crate) fn sweep_child_tokens(&self, panes: &std::collections::HashSet<&str>) {
        let Some(full) = self.control.lock().unwrap().as_ref().map(|c| c.token_file.clone()) else { return };
        let prefix = Child::Pane(String::new()).file(&full);
        let (Some(dir), Some(prefix)) = (full.parent(), prefix.file_name().and_then(|n| n.to_str())) else { return };
        let prefix = format!("{prefix}.");
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if name.to_str().and_then(|n| n.strip_prefix(&prefix)).is_some_and(|pane| !panes.contains(pane)) {
                if let Err(e) = std::fs::remove_file(entry.path()) {
                    tracing::warn!(path = %entry.path().display(), error = %e, "could not remove a closed pane's token file");
                }
            }
        }
    }

    /// Why `child` may not send `msg`, with the request number to answer: it may not answer a
    /// permission request, let a device in, or name another caller (ADR-0084).
    pub(crate) fn child_refusal(&self, child: &Child, msg: &ClientMsg) -> Option<(Option<u64>, String)> {
        const PERSON: &str = "a permission is the person's to answer, in Wheel or on the phone";
        const PAIRING: &str = "a device is let in from the app, Settings, or `wheeld pair` outside Wheel";
        let refused = |req: &Option<u64>, why: &str| Some((*req, why.to_string()));
        let naming = |req: &Option<u64>, pane: &str| self.child_may_be(child, pane).err().map(|why| (*req, why));
        match msg {
            ClientMsg::PermAnswer { req, .. } => refused(req, PERSON),
            ClientMsg::AgentConfigSet { req, config, .. } if PERMISSION_CONFIG.contains(&config.as_str()) => refused(req, PERSON),
            ClientMsg::PairingIssue { req } | ClientMsg::DeviceAllow { req, .. } | ClientMsg::TailnetSet { req, enabled: true } => {
                refused(req, PAIRING)
            }
            ClientMsg::SettingSet { req, key, .. } if admits_devices(key) => refused(req, PAIRING),
            ClientMsg::PaneReport { req, pane, .. }
            | ClientMsg::PaneReportConversation { req, pane, .. }
            | ClientMsg::PaneReportContext { req, pane, .. }
            | ClientMsg::PluginAction { req, pane, .. }
            | ClientMsg::PluginEmbed { req, pane, .. }
            | ClientMsg::PluginStream { req, pane, .. }
            | ClientMsg::FeedSubscribe { req, pane, .. }
            | ClientMsg::FeedUnsubscribe { req, pane, .. } => naming(req, pane),
            ClientMsg::StorePut { req, plugin, .. }
            | ClientMsg::StoreGet { req, plugin, .. }
            | ClientMsg::StoreList { req, plugin, .. }
            | ClientMsg::StoreDelete { req, plugin, .. } => match child {
                Child::Plugin(own) if own != plugin => refused(req, &format!("the backend of plugin {own} may not use {plugin}'s values")),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether `child` may act as `pane`: its own pane, or a backend as its own plugin's address.
    pub(crate) fn child_may_be(&self, child: &Child, pane: &str) -> Result<(), String> {
        let own = match child {
            Child::Pane(own) => own == pane,
            Child::Plugin(own) => wheel_proto::parse_plugin_address(pane).is_some_and(|(plugin, _)| plugin == own),
            Child::Other => false,
        };
        let who = match child {
            Child::Pane(own) => format!("a process of pane {own}"),
            Child::Plugin(own) => format!("the backend of plugin {own}"),
            Child::Other => "a command of no pane".to_string(),
        };
        own.then_some(()).ok_or_else(|| format!("{who} may not act as {pane}"))
    }

    /// Why `child` may not type into terminal `term`: its agent waits on the person, so a key
    /// would answer for them.
    pub(crate) fn child_typing_refusal(&self, term: &str) -> Option<&'static str> {
        (self.term_agent_status(term) == Some(ReportedStatus::NeedsYou))
            .then_some("the agent here waits on a permission prompt, which only the person answers")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_names_only_what_it_was_made_for() {
        for child in [Child::Pane("p3".into()), Child::Plugin("a.b".into()), Child::Other] {
            let token = child.token("master");
            assert_eq!(Child::of(&token, "master"), Some(child));
            assert_eq!(Child::of(&token, "another"), None);
        }
        let token = Child::Pane("p3".into()).token("master");
        assert_eq!(Child::of(&token.replace("~p3~", "~p4~"), "master"), None);
        let token = page("p3", None, "master");
        assert_eq!(page_of(&token, "p3", "master"), Some(None));
        assert_eq!(page_of(&token, "p4", "master"), None);
        assert_eq!(Child::of(&token, "master"), None, "a page token is no child token");
        assert_eq!(page_of(&page("p3", Some("d1"), "master"), "p3", "master"), Some(Some("d1")));
        assert_eq!(page_of(&token.replace("~-~", "~d1~"), "p3", "master"), None);
    }

    #[test]
    fn a_childs_file_sits_beside_the_token_file() {
        let full = Path::new("/s/token");
        assert_eq!(Child::Pane("p3".into()).file(full), Path::new("/s/token.pane.p3"));
        assert_eq!(Child::Plugin("runner".into()).file(full), Path::new("/s/token.plugin.runner"));
        assert_eq!(Child::Other.file(full), Path::new("/s/token.other"));
    }
}
