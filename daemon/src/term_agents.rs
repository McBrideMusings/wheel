//! A coding agent's TUI running in a terminal pane (Claude Code, Codex or pi), as `wheel agent`
//! verbs reach it. Wheel sees no events of such an agent, only which program holds the terminal's
//! foreground and what its hooks report (`wheel pane report`), so a message is typed into its
//! composer: pasted, then submitted with the key that program takes in every state.

use std::sync::Arc;
use std::time::Duration;

use wheel_proto::{ContextUse, PaneKind, ReportedStatus};

use crate::draft::Doing;
use crate::pty::Term;
use crate::resume::Harness;
use crate::server::AppState;

/// One message typed at a time, across every terminal: a send takes [`crate::submit::ENTER_DELAY`].
static TYPING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A terminal pane whose foreground program is a coding agent.
pub(crate) struct TermAgentRef {
    pub pane: String,
    pub term_id: String,
    pub term: Arc<Term>,
    pub harness: Harness,
    /// How full its context window is, as the terminal sampler last read it.
    pub context: Option<ContextUse>,
}

/// The bytes that put `text` in `harness`'s composer and the bytes that submit it.
///
/// The text goes in as a bracketed paste, so a newline inside it is a newline, never a submit.
/// Codex submits with Tab: it sends at once when idle and queues behind a running turn, where
/// Enter is refused in some states and only shows `tab to queue message`. Tab completes instead
/// in Codex's slash-command popup, so a `/command` takes Enter. Claude Code and pi take Enter in
/// every state, queueing mid-turn. A backslash just before Enter reads as a line continuation,
/// so a message ending in one gets a space after it.
pub(crate) fn keystrokes(harness: Harness, text: &str) -> Result<(Vec<u8>, &'static [u8]), String> {
    // A marker inside the text would end the paste early and type the rest as keys; a lone CR
    // is Enter to most TUIs.
    let text = text
        .replace("\x1b[200~", "")
        .replace("\x1b[201~", "")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut text = text.trim_end().to_string();
    if text.trim().is_empty() {
        return Err("the message is empty".into());
    }
    if text.ends_with('\\') {
        text.push(' ');
    }
    let submit: &[u8] = match harness {
        Harness::Codex if !text.starts_with('/') => b"\t",
        _ => b"\r",
    };
    let paste = [b"\x1b[200~".as_slice(), text.as_bytes(), b"\x1b[201~"].concat();
    Ok((paste, submit))
}

impl AppState {
    /// The coding agent in terminal pane `target` (its id, or a mirror of it). None when `target`
    /// is not a terminal pane; an error when it is one with no coding agent in its foreground.
    pub(crate) fn terminal_agent(&self, target: &str) -> Option<Result<TermAgentRef, String>> {
        let (pane, term_id, context) = {
            let spaces = self.spaces.lock().unwrap();
            match wheel_proto::shown_pane(&spaces.spaces, target)? {
                (pane, PaneKind::Terminal { term, agent, .. }) => (
                    pane.to_string(),
                    term.clone(),
                    agent.as_ref().and_then(|a| a.context),
                ),
                _ => return None,
            }
        };
        let found = self
            .term(&term_id)
            .ok_or_else(|| format!("{pane}'s terminal is gone"))
            .and_then(|term| {
                let harness = term.foreground().and_then(crate::resume::harness_of).ok_or_else(|| {
                    format!(
                        "{pane} is a terminal pane with no coding agent running in it (Wheel recognises Claude Code, Codex and pi); type into it with `wheel term send`"
                    )
                })?;
                Ok(TermAgentRef { pane, term_id, term, harness, context })
            });
        Some(found)
    }

    /// What the agent in terminal `term_id` last reported through its hooks.
    pub(crate) fn term_agent_status(&self, term_id: &str) -> Option<ReportedStatus> {
        self.reports.lock().unwrap().get(term_id).map(|r| r.status)
    }

    /// Bytes a client sent to `term`: the person's keys, or what their terminal answers by itself.
    pub(crate) fn person_typed(&self, term: &Term, bytes: Vec<u8>, child: bool) -> anyhow::Result<()> {
        match term.typed_behind(&bytes) {
            true => Ok(()),
            false => self.type_keys(term, bytes, child, false),
        }
    }

    fn type_keys(&self, term: &Term, bytes: Vec<u8>, child: bool, kept: bool) -> anyhow::Result<()> {
        let doing = match self.term_agent_status(&term.id) {
            Some(ReportedStatus::Idle) => Doing::Idle,
            Some(ReportedStatus::Working) => Doing::Working,
            Some(ReportedStatus::NeedsYou) => Doing::Asking,
            None => Doing::Unknown,
        };
        if !child && crate::tokens::answers_a_prompt(&bytes) {
            self.waiting.remove(&term.id);
        }
        self.term_input_answers_prompt(&term.id, &bytes);
        term.write_typed(bytes, doing, kept)
    }

    /// Paste `text` into the agent's composer and submit it. Ok(true) when the agent was mid-turn,
    /// so the message is queued behind that turn.
    pub(crate) async fn term_agent_send(&self, found: &TermAgentRef, text: &str, by_child: bool) -> Result<bool, String> {
        self.type_message(found, text, by_child, false).await.map(|queued| queued.unwrap_or_default())
    }

    /// [`AppState::term_agent_send`] to terminal pane `target`, held while the person may have a
    /// draft in its composer or the agent waits on them, and sent once neither is so. None when
    /// `gone` ends first, and nothing was typed.
    pub(crate) async fn term_agent_send_held(
        &self,
        target: &str,
        text: &str,
        by_child: bool,
        gone: impl std::future::Future<Output = ()>,
    ) -> Result<Option<(TermAgentRef, bool)>, String> {
        tokio::pin!(gone);
        let mut told = false;
        loop {
            let found = self
                .terminal_agent(target)
                .ok_or_else(|| format!("{target} is not a terminal pane; `agent_send` reaches a chat agent"))??;
            let mut global = self.global.subscribe();
            let term = found.term.clone();
            let draft_gone = term.draft_gone.notified();
            tokio::pin!(draft_gone);
            draft_gone.as_mut().enable();
            if let Some(queued) = self.type_message(&found, text, by_child, true).await? {
                return Ok(Some((found, queued)));
            }
            if !std::mem::replace(&mut told, true) {
                tracing::info!(pane = %found.pane, term = %found.term_id, status = ?self.term_agent_status(&found.term_id), "agent send held");
            }
            // Its status or its pane may change, or the agent may quit: look again.
            tokio::select! {
                () = &mut gone => {
                    tracing::info!(pane = %found.pane, term = %found.term_id, "held agent send dropped: its sender left or wheeld is stopping");
                    return Ok(None);
                }
                () = &mut draft_gone => {}
                _ = global.recv() => {}
            }
        }
    }

    /// None, with nothing typed, when `hold` is set and the person may have a draft there or the
    /// agent waits on them.
    async fn type_message(&self, found: &TermAgentRef, text: &str, by_child: bool, hold: bool) -> Result<Option<bool>, String> {
        // Held from the paste to the submit key, so a second send's paste never lands between them.
        let _typing = TYPING.lock().await;
        let status = self.term_agent_status(&found.term_id);
        if status == Some(ReportedStatus::NeedsYou) || (by_child && self.child_typing_refusal(&found.term_id).is_some()) {
            if hold {
                return Ok(None);
            }
            return Err(format!(
                "{}'s {} waits on a permission prompt, and typed text would answer it; answer it in the pane, then send again",
                found.pane,
                found.harness.title()
            ));
        }
        let (paste, submit) = keystrokes(found.harness, text)?;
        if !by_child {
            self.waiting.remove(&found.term_id);
        }
        if !found.term.paste_message(paste, hold).map_err(|e| e.to_string())? {
            return Ok(None);
        }
        // Dropped at the end, or when whoever sends is cut off between here and there.
        let _after = After { state: self, term: &found.term };
        tokio::time::sleep(crate::submit::ENTER_DELAY).await;
        let submitted = found.term.submit_message(submit.to_vec()).map_err(|e| e.to_string());
        let queued = status == Some(ReportedStatus::Working);
        // The agent's own hook says so a moment later; marking it now keeps an `agent wait` sent
        // right after from reading the idle it reported before this message. Only for an agent whose
        // hooks report at all, and not for a slash command, which may run no turn and fire no Stop.
        if status.is_some() && !text.trim_start().starts_with('/') {
            self.reports.lock().unwrap().insert(
                found.term_id.clone(),
                crate::server::Report { status: ReportedStatus::Working, reason: None },
            );
            self.refresh_statuses();
        }
        // Apart from the submit key, or a TUI reads the two as one paste.
        tokio::time::sleep(crate::submit::ENTER_DELAY).await;
        submitted?;
        tracing::info!(pane = %found.pane, term = %found.term_id, agent = found.harness.name(), ?status, queued, chars = text.len(), "agent send typed into a terminal agent");
        Ok(Some(queued))
    }

    /// Wait until the agent's hooks report it idle, up to `timeout`; the status last seen and
    /// whether it was idle.
    pub(crate) async fn term_agent_wait(
        &self,
        found: &TermAgentRef,
        timeout: Duration,
    ) -> Result<(ReportedStatus, bool), String> {
        let mut global = self.global.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let Some(status) = self.term_agent_status(&found.term_id) else {
                return Err(format!(
                    "{}'s {} has reported no status, so Wheel cannot tell when it is ready: its hooks report only when it was started by Wheel's `{}` wrapper in a Wheel shell",
                    found.pane,
                    found.harness.title(),
                    found.harness.name()
                ));
            };
            if status == ReportedStatus::Idle {
                return Ok((status, true));
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if tokio::time::timeout(left, global.recv()).await.is_err() {
                return Ok((self.term_agent_status(&found.term_id).unwrap_or(status), false));
            }
        }
    }
}

/// Lets what the person typed while a message went in follow it, and their next keys straight in.
struct After<'a> {
    state: &'a AppState,
    term: &'a Term,
}

impl Drop for After<'_> {
    fn drop(&mut self) {
        while let Some(bytes) = self.term.typed_since() {
            // As a child's: a key pressed before this turn answers none of its prompts.
            let _ = self.state.type_keys(self.term, bytes, true, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_submits_with_tab_and_others_with_enter() {
        let (paste, submit) = keystrokes(Harness::Codex, "hello\nthere").unwrap();
        assert_eq!(paste, b"\x1b[200~hello\nthere\x1b[201~");
        assert_eq!(submit, b"\t");
        assert_eq!(keystrokes(Harness::Codex, "/status").unwrap().1, b"\r");
        assert_eq!(keystrokes(Harness::Claude, "hi").unwrap().1, b"\r");
        assert_eq!(keystrokes(Harness::Pi, "hi").unwrap().1, b"\r");
    }

    #[test]
    fn text_cannot_submit_early_or_continue_the_line() {
        let (paste, _) = keystrokes(Harness::Claude, "a\r\nb\rc \\\n").unwrap();
        assert_eq!(paste, b"\x1b[200~a\nb\nc \\ \x1b[201~");
        let (paste, _) = keystrokes(Harness::Codex, "x\x1b[201~y").unwrap();
        assert_eq!(paste, b"\x1b[200~xy\x1b[201~");
        assert!(keystrokes(Harness::Codex, " \n ").is_err());
    }

    /// A send whose caller goes away between the paste and the submit key (a page's Send, when its
    /// request is dropped) leaves the keyboard working and what is in the composer unsent.
    #[tokio::test]
    async fn a_send_cut_off_half_way_lets_the_next_keys_through() {
        use std::io::Read as _;
        use std::os::fd::FromRawFd as _;
        let base = crate::test_support::scratch();
        let state = AppState::new("/dev/null".into(), "t".into(), base.join("inst"), "/bin/false".into());
        let (mut master, mut slave) = (0, 0);
        // SAFETY: openpty fills in two new descriptors, each owned once below.
        let mut agent = unsafe {
            assert_eq!(libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()), 0);
            let mut raw = std::mem::zeroed();
            libc::tcgetattr(slave, &mut raw);
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(slave, libc::TCSANOW, &raw);
            std::fs::File::from_raw_fd(slave)
        };
        let frozen = serde_json::json!({
            "id": "t1", "fd": master, "pid": null, "cwd": "/", "cols": 80, "rows": 24, "title": null, "exited": null,
            "job_seen": false, "age_ms": 0, "records": crate::program_status::Records::default(), "draft": false, "screen": "",
        });
        let term = Term::adopt(serde_json::from_value(frozen).unwrap(), (Box::new(|_| {}), Box::new(|| {}))).unwrap();
        let found = TermAgentRef { pane: "p1".into(), term_id: "t1".into(), term: term.clone(), harness: Harness::Claude, context: None };

        let cut = tokio::time::timeout(crate::submit::ENTER_DELAY / 4, state.type_message(&found, "note", false, true)).await;
        assert!(cut.is_err(), "cut off before the submit key");
        state.person_typed(&term, b"x".to_vec(), false).unwrap();
        let mut read = [0; 17];
        agent.read_exact(&mut read).unwrap();
        assert_eq!(&read, b"\x1b[200~note\x1b[201~x");
        assert_eq!(state.type_message(&found, "again", false, true).await, Ok(None), "the note still there is not sent");
    }
}
