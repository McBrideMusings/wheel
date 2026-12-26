//! Named leases a connection holds until it releases them or closes: one holder per key, and a claim from
//! another connection takes the key over. Each client's voice call holds a key of its own, `voice.<id>`
//! (a client that names none holds `voice`), so one client's call never takes another's.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// Each change is announced while the table is locked, so announcements arrive in the order the changes
/// happened and the last one every connection hears names the real holder.
#[derive(Default)]
pub(crate) struct Leases {
    held: Mutex<HashMap<String, Held>>,
    /// Numbers claims, so a connection's newest key is known.
    claims: AtomicU64,
}

/// A key's holder, the token it claimed with, and the claim's number.
struct Held {
    peer: SocketAddr,
    token: Option<String>,
    claim: u64,
}

/// The keys voice calls hold.
fn is_voice(key: &str) -> bool {
    key == "voice" || key.starts_with("voice.")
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
        held.insert(key.to_owned(), Held { peer, token, claim: self.claims.fetch_add(1, Ordering::SeqCst) });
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
        if held.get(key).is_some_and(|h| h.peer != peer && h.token.as_deref() != Some(token)) {
            return Err(format!("another connection holds the {key} lease"));
        }
        held.insert(key.to_owned(), Held { peer, token: Some(token.to_owned()), claim: self.claims.fetch_add(1, Ordering::SeqCst) });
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
        if held.get(key).map(|h| h.peer) != Some(peer) {
            return Err(format!("this connection does not hold {key}"));
        }
        held.remove(key);
        announce(key, None);
        Ok(())
    }

    /// `peer` disconnected: drop and announce every key it held.
    pub(crate) fn gone(&self, peer: SocketAddr, announce: impl Fn(&str, Option<String>)) {
        let mut held = self.held.lock().unwrap();
        held.retain(|key, h| {
            let keep = h.peer != peer;
            if !keep {
                announce(key, None);
            }
            keep
        });
    }

    /// Run `f` with the voice key `peer` claimed last, the table locked so that cannot change
    /// meanwhile; refused when it holds none.
    pub(crate) fn while_voicing<T>(&self, peer: SocketAddr, f: impl FnOnce(&str) -> T) -> Result<T, String> {
        let held = self.held.lock().unwrap();
        let newest = held.iter().filter(|(k, h)| h.peer == peer && is_voice(k)).max_by_key(|(_, h)| h.claim);
        match newest {
            Some((key, _)) => Ok(f(key)),
            None => Err("this connection does not hold the voice lease".to_owned()),
        }
    }

    /// Run `f` with each held voice key and its holder, the table locked so none changes meanwhile.
    pub(crate) fn with_voice_holders<T>(&self, f: impl FnOnce(&HashMap<&str, SocketAddr>) -> T) -> T {
        let held = self.held.lock().unwrap();
        let holders = held.iter().filter(|(k, _)| is_voice(k)).map(|(k, h)| (k.as_str(), h.peer)).collect();
        f(&holders)
    }

    /// Every held key and its holder's id, for `status`.
    pub(crate) fn holders(&self) -> BTreeMap<String, String> {
        let held = self.held.lock().unwrap();
        held.iter()
            .map(|(k, h)| (k.clone(), h.peer.to_string()))
            .collect()
    }
}

impl crate::server::AppState {
    /// Give `key` to `peer` and tell every connection.
    pub(crate) fn lease_claim(&self, key: &str, peer: SocketAddr, token: Option<String>) -> Result<String, String> {
        let owner = self.leases.claim(key, peer, token, |k, o| self.lease_changed(k, o))?;
        self.drop_unleased_voice();
        Ok(owner)
    }

    /// `lease_reclaim`: take `key` back unless another connection took it.
    pub(crate) fn lease_reclaim(&self, key: &str, token: &str, peer: SocketAddr) -> Result<String, String> {
        let owner = self.leases.reclaim(key, token, peer, |k, o| self.lease_changed(k, o))?;
        self.drop_unleased_voice();
        Ok(owner)
    }

    /// `peer` gives `key` up, and every connection is told.
    pub(crate) fn lease_release(&self, key: &str, peer: SocketAddr) -> Result<(), String> {
        self.leases.release(key, peer, |k, o| self.lease_changed(k, o))?;
        self.drop_unleased_voice();
        Ok(())
    }

    /// `peer` disconnected: every key it held is released and announced.
    pub(crate) fn leases_gone(&self, peer: SocketAddr) {
        self.leases.gone(peer, |k, o| self.lease_changed(k, o));
        self.voice_latest.lock().unwrap().remove(&peer);
        self.drop_unleased_voice();
    }

    /// Number an `agent_voice` call as it arrives: a voice agent still starting yields to a later
    /// call from the same connection.
    pub(crate) fn voice_call(&self, peer: SocketAddr) -> u64 {
        let call = self.voice_calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.voice_latest.lock().unwrap().insert(peer, call);
        call
    }

    /// Name the agent this connection's call talks to, or clear it; only a `voice` lease holder may
    /// (ADR-0055). A named agent gets a voice agent speaking for it to `out`, that connection
    /// (ADR-0059).
    pub(crate) async fn agent_voice(
        &self,
        call: u64,
        agent: Option<&str>,
        peer: SocketAddr,
        out: &tokio::sync::mpsc::Sender<wheel_proto::ServerMsg>,
    ) -> Result<(), String> {
        let agent = agent.map(|a| self.resolve_agent(a).map(|r| r.agent)).transpose()?;
        // Checked before the voice agent starts, so a refusal starts nothing.
        self.leases.while_voicing(peer, |_| {})?;
        let next = match agent {
            Some(agent) => {
                let voice = crate::voice_agent::VoiceAgent::start(&agent, self.voice_model(agent.harness()), out.clone()).await?;
                Some((agent, voice))
            }
            None => None,
        };
        // Checked again under the table's lock, so a takeover cannot land between the check and
        // the mark; a voice agent started for a lost lease, or for a call a later one replaced
        // while it started, is dropped, which ends it.
        self.leases.while_voicing(peer, |key| {
            if self.voice_latest.lock().unwrap().get(&peer) != Some(&call) {
                return Err("a later agent_voice replaced this one".to_owned());
            }
            self.set_voiced(peer, next.map(|(agent, voice)| Voiced { key: key.to_owned(), call, agent, voice }));
            Ok(())
        })?
    }

    /// `agent_voice_heard`: only a `voice` lease holder, about the agent it named.
    pub(crate) fn voice_heard(&self, agent: &str, heard: String, peer: SocketAddr) -> Result<(), String> {
        let agent = self.resolve_agent(agent)?.agent;
        self.leases.while_voicing(peer, |_| {
            match self.voiced.lock().unwrap().get(&peer) {
                Some(v) if std::sync::Arc::ptr_eq(&v.agent, &agent) => {
                    agent.set_voice_heard(heard);
                    Ok(())
                }
                _ => Err("voice mode is not talking to that agent".to_owned()),
            }
        })?
    }

    /// Move this connection's voice line to `next`.
    fn set_voiced(&self, peer: SocketAddr, next: Option<Voiced>) {
        let mut voiced = self.voiced.lock().unwrap();
        let was = voiced.remove(&peer);
        if let Some(v) = next {
            v.agent.set_voice(true);
            tracing::info!(agent = %v.agent.name, %peer, pid = v.voice.pid, "voice line on");
            voiced.insert(peer, v);
        }
        voice_off(&voiced, peer, was);
    }

    /// Turn off the voice line of each connection `pred` picks.
    fn clear_voiced(&self, pred: impl Fn(&SocketAddr, &Voiced) -> bool) {
        let mut voiced = self.voiced.lock().unwrap();
        let gone: Vec<SocketAddr> = voiced.iter().filter(|(p, v)| pred(p, v)).map(|(p, _)| *p).collect();
        for peer in gone {
            let was = voiced.remove(&peer);
            voice_off(&voiced, peer, was);
        }
    }

    /// A call whose key its connection no longer holds is over.
    fn drop_unleased_voice(&self) {
        self.leases.with_voice_holders(|holders| self.clear_voiced(|peer, v| holders.get(v.key.as_str()) != Some(peer)));
    }

    /// `agent` ended: no call talks to it.
    pub(crate) fn voice_ended(&self, agent: &std::sync::Arc<crate::agent::Agent>) {
        self.clear_voiced(|_, v| std::sync::Arc::ptr_eq(&v.agent, agent));
    }

    fn lease_changed(&self, key: &str, owner: Option<String>) {
        let _ = self.global.send(wheel_proto::ServerMsg::Lease {
            key: key.to_owned(),
            owner,
        });
    }
}

/// The agent one connection's voice call talks to, and the voice agent speaking for it there.
pub(crate) struct Voiced {
    /// The lease key the call was named under.
    pub key: String,
    /// Its `agent_voice` call's number.
    pub call: u64,
    pub agent: std::sync::Arc<crate::agent::Agent>,
    pub voice: crate::voice_agent::VoiceAgent,
}

/// Turn the voice line off on the agent `was` talked to, unless another call still talks to it;
/// dropping its voice agent ends that process.
fn voice_off(left: &HashMap<SocketAddr, Voiced>, peer: SocketAddr, was: Option<Voiced>) {
    if let Some(Voiced { agent, voice, .. }) = was {
        if !left.values().any(|v| std::sync::Arc::ptr_eq(&v.agent, &agent)) {
            agent.set_voice(false);
        }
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
