//! Named leases a connection holds until it releases them or closes: one holder per key, and a claim from
//! another connection takes the key over. Voice mode holds `voice`.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::Mutex;

/// Each change is announced while the table is locked, so announcements arrive in the order the changes
/// happened and the last one every connection hears names the real holder.
#[derive(Default)]
pub(crate) struct Leases {
    /// Each key's holder, and the token it claimed with.
    held: Mutex<HashMap<String, (SocketAddr, Option<String>)>>,
}

/// A key is 1–64 characters of `a-z`, `0-9`, `.`, `_` and `-`: a name, never data.
fn check_key(key: &str) -> Result<(), String> {
    let ok = (1..=64).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "lease key {key:?} is not 1-64 characters of a-z, 0-9, '.', '_' or '-'"
        ))
    }
}

impl Leases {
    /// Give `key` to `peer` and announce it; returns the holder's id as `lease` names it.
    pub(crate) fn claim(
        &self,
        key: &str,
        peer: SocketAddr,
        token: Option<String>,
        announce: impl Fn(&str, Option<String>),
    ) -> Result<String, String> {
        check_key(key)?;
        let mut held = self.held.lock().unwrap();
        held.insert(key.to_owned(), (peer, token));
        let owner = peer.to_string();
        announce(key, Some(owner.clone()));
        Ok(owner)
    }

    /// [`Leases::claim`], refused while another connection holds `key` under another token.
    pub(crate) fn reclaim(
        &self,
        key: &str,
        token: &str,
        peer: SocketAddr,
        announce: impl Fn(&str, Option<String>),
    ) -> Result<String, String> {
        check_key(key)?;
        let mut held = self.held.lock().unwrap();
        if held.get(key).is_some_and(|(p, t)| *p != peer && t.as_deref() != Some(token)) {
            return Err(format!("another connection holds the {key} lease"));
        }
        held.insert(key.to_owned(), (peer, Some(token.to_owned())));
        let owner = peer.to_string();
        announce(key, Some(owner.clone()));
        Ok(owner)
    }

    /// `peer` gives `key` up, announced; refused when it does not hold it.
    pub(crate) fn release(
        &self,
        key: &str,
        peer: SocketAddr,
        announce: impl Fn(&str, Option<String>),
    ) -> Result<(), String> {
        check_key(key)?;
        let mut held = self.held.lock().unwrap();
        if held.get(key).map(|h| h.0) != Some(peer) {
            return Err(format!("this connection does not hold {key}"));
        }
        held.remove(key);
        announce(key, None);
        Ok(())
    }

    /// `peer` disconnected: drop and announce every key it held.
    pub(crate) fn gone(&self, peer: SocketAddr, announce: impl Fn(&str, Option<String>)) {
        let mut held = self.held.lock().unwrap();
        held.retain(|key, (p, _)| {
            let keep = *p != peer;
            if !keep {
                announce(key, None);
            }
            keep
        });
    }

    /// Run `f` while `peer` holds `key`, with the table locked so the holder cannot change meanwhile;
    /// refused when it does not hold it.
    pub(crate) fn while_held<T>(&self, key: &str, peer: SocketAddr, f: impl FnOnce() -> T) -> Result<T, String> {
        let held = self.held.lock().unwrap();
        if held.get(key).map(|h| h.0) != Some(peer) {
            return Err(format!("this connection does not hold the {key} lease"));
        }
        Ok(f())
    }

    /// Every held key and its holder's id, for `status`.
    pub(crate) fn holders(&self) -> BTreeMap<String, String> {
        let held = self.held.lock().unwrap();
        held.iter()
            .map(|(k, (p, _))| (k.clone(), p.to_string()))
            .collect()
    }
}

impl crate::server::AppState {
    /// Give `key` to `peer` and tell every connection.
    pub(crate) fn lease_claim(&self, key: &str, peer: SocketAddr, token: Option<String>) -> Result<String, String> {
        self.leases
            .claim(key, peer, token, |k, o| self.lease_changed(k, o))
    }

    /// `lease_reclaim`: take `key` back unless another connection took it.
    pub(crate) fn lease_reclaim(&self, key: &str, token: &str, peer: SocketAddr) -> Result<String, String> {
        self.leases
            .reclaim(key, token, peer, |k, o| self.lease_changed(k, o))
    }

    /// `peer` gives `key` up, and every connection is told.
    pub(crate) fn lease_release(&self, key: &str, peer: SocketAddr) -> Result<(), String> {
        self.leases
            .release(key, peer, |k, o| self.lease_changed(k, o))
    }

    /// `peer` disconnected: every key it held is released and announced.
    pub(crate) fn leases_gone(&self, peer: SocketAddr) {
        self.leases.gone(peer, |k, o| self.lease_changed(k, o));
    }

    /// Name the agent voice mode talks to, or clear it; only the `voice` holder may (ADR-0055). A
    /// named agent gets a voice agent speaking for it to `out`, the holder's connection (ADR-0059).
    /// `call` is this call's number from `voice_calls`; a later call wins over one still starting.
    pub(crate) async fn agent_voice(
        &self,
        call: u64,
        agent: Option<&str>,
        peer: SocketAddr,
        out: &tokio::sync::mpsc::Sender<wheel_proto::ServerMsg>,
    ) -> Result<(), String> {
        use std::sync::atomic::Ordering;
        let agent = agent.map(|a| self.resolve_agent(a).map(|r| r.agent)).transpose()?;
        // Checked before the voice agent starts, so a refusal starts nothing.
        self.leases.while_held("voice", peer, || {})?;
        let next = match agent {
            Some(agent) => {
                let voice = crate::voice_agent::VoiceAgent::start(&agent, out.clone()).await?;
                Some(Voiced { peer, agent, voice })
            }
            None => None,
        };
        // Checked again under the table's lock, so a takeover cannot land between the check and
        // the mark; a voice agent started for a lost lease, or for a call a later one replaced
        // while it started, is dropped, which ends it.
        self.leases.while_held("voice", peer, || {
            if self.voice_calls.load(Ordering::SeqCst) != call {
                return Err("a later agent_voice replaced this one".to_owned());
            }
            self.set_voiced(next);
            Ok(())
        })?
    }

    /// `agent_voice_heard`: only the `voice` holder, about the agent it named.
    pub(crate) fn voice_heard(&self, agent: &str, heard: String, peer: SocketAddr) -> Result<(), String> {
        let agent = self.resolve_agent(agent)?.agent;
        self.leases.while_held("voice", peer, || {
            match self.voiced.lock().unwrap().as_ref() {
                Some(v) if std::sync::Arc::ptr_eq(&v.agent, &agent) => {
                    agent.set_voice_heard(heard);
                    Ok(())
                }
                _ => Err("voice mode is not talking to that agent".to_owned()),
            }
        })?
    }

    /// Move the voice line to `next`, turning it off on the agent that had it.
    fn set_voiced(&self, next: Option<Voiced>) {
        let mut voiced = self.voiced.lock().unwrap();
        voice_off(voiced.take());
        if let Some(v) = &next {
            v.agent.set_voice(true);
            tracing::info!(agent = %v.agent.name, peer = %v.peer, pid = v.voice.pid, "voice line on");
        }
        *voiced = next;
    }

    /// Turn the voice line off when the voiced agent and its connection match `pred`.
    fn clear_voiced_if(&self, pred: impl FnOnce(&SocketAddr, &std::sync::Arc<crate::agent::Agent>) -> bool) {
        let mut voiced = self.voiced.lock().unwrap();
        if voiced.as_ref().is_some_and(|v| pred(&v.peer, &v.agent)) {
            voice_off(voiced.take());
        }
    }

    /// `agent` ended: voice mode talks to nobody when it was the one.
    pub(crate) fn voice_ended(&self, agent: &std::sync::Arc<crate::agent::Agent>) {
        self.clear_voiced_if(|_, a| std::sync::Arc::ptr_eq(a, agent));
    }

    fn lease_changed(&self, key: &str, owner: Option<String>) {
        if key == "voice" {
            self.clear_voiced_if(|peer, _| owner.as_deref() != Some(peer.to_string().as_str()));
        }
        let _ = self.global.send(wheel_proto::ServerMsg::Lease {
            key: key.to_owned(),
            owner,
        });
    }
}

/// The agent voice mode talks to, the connection that named it, and the voice agent speaking for
/// it there.
pub(crate) struct Voiced {
    pub peer: SocketAddr,
    pub agent: std::sync::Arc<crate::agent::Agent>,
    pub voice: crate::voice_agent::VoiceAgent,
}

/// Turn the voice line off on the agent that had it; dropping its voice agent ends that process.
fn voice_off(was: Option<Voiced>) {
    if let Some(Voiced { peer, agent, voice }) = was {
        agent.set_voice(false);
        tracing::info!(agent = %agent.name, %peer, pid = voice.pid, "voice line off");
    }
}

#[cfg(test)]
mod tests {
    use super::Leases;
    use std::sync::Mutex;

    #[test]
    fn a_claim_takes_over_and_a_close_drops_only_its_own_keys() {
        let (a, b) = (
            "127.0.0.1:1".parse().unwrap(),
            "127.0.0.1:2".parse().unwrap(),
        );
        let heard = Mutex::new(Vec::new());
        let say = |k: &str, o: Option<String>| heard.lock().unwrap().push((k.to_owned(), o));
        let l = Leases::default();
        assert_eq!(l.claim("voice", a, None, say).unwrap(), "127.0.0.1:1");
        l.claim("voice", b, None, say).unwrap();
        assert!(l.release("voice", a, say).is_err());
        l.claim("other", a, None, say).unwrap();
        assert_eq!(
            l.holders().get("other").map(String::as_str),
            Some("127.0.0.1:1")
        );
        l.gone(a, say);
        assert!(l.release("voice", b, say).is_ok());
        l.gone(b, say);
        assert!(l.holders().is_empty());
        assert!(l.claim("Voice!", a, None, say).is_err() && l.claim("", a, None, say).is_err());
        let heard = heard.into_inner().unwrap();
        let owners: Vec<_> = heard
            .iter()
            .map(|(k, o)| format!("{k}={}", o.as_deref().unwrap_or("-")))
            .collect();
        assert_eq!(
            owners,
            [
                "voice=127.0.0.1:1",
                "voice=127.0.0.1:2",
                "other=127.0.0.1:1",
                "other=-",
                "voice=-"
            ]
        );
    }
}
