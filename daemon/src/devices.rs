//! Paired devices and the one-time tokens that pair them (ADR-0015).
//!
//! A pairing token works once and for five minutes. A phone presents it on the remote listener and
//! is given a credential of its own; the daemon keeps only the credential's SHA-256, in
//! `devices.json` in the instance directory, so a copy of that file opens nothing. Revoking a
//! device deletes its row, which refuses its credential from then on.
//!
//! A row also goes, and its credential with it, when it is left unused for [`UNUSED_LIFE`]. Use is
//! presenting the credential or holding a connection open with it. A newly paired row is pending
//! until the device first presents its credential, which shows it received it; one still pending
//! when its pairing token's life is over goes too.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use wheel_proto::DeviceInfo;

/// How long a pairing token works.
pub const TOKEN_LIFE: Duration = Duration::from_secs(300);
/// How long a device keeps its pairing without using its credential.
pub const UNUSED_LIFE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How stale the saved last use may be before a use writes it again.
const SAVE_USE_EVERY: Duration = Duration::from_secs(60 * 60);
/// Tokens waiting to be used at once; a further request drops the oldest.
const PENDING_LIMIT: usize = 16;
const FILE: &str = "devices.json";

#[derive(Serialize, Deserialize, Clone)]
struct Device {
    id: String,
    name: String,
    /// SHA-256 of the credential, lowercase hex; empty once refused.
    hash: String,
    /// The Tailscale node this device is, when it came in over the tailnet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    node: Option<String>,
    /// A revoked tailnet node: kept, so Tailscale still naming its owner does not let it back in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    refused: bool,
    paired_ms: u64,
    /// When the credential was last in use; zero in a row that never recorded one.
    #[serde(default)]
    last_seen_ms: u64,
    /// Set while the device has not shown that it holds its credential: when the row goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_until_ms: Option<u64>,
    /// The phone's push token, once it has registered one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    push_token: Option<String>,
    /// The phone's Live Activity push-to-start token, once it has registered one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    activity_start: Option<String>,
    /// The push token of each session's running Live Activity, by session id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    activities: BTreeMap<String, String>,
}

struct Pending {
    token: String,
    until: Instant,
}

impl Device {
    /// Why the row's time is over at `now`, if it is. A row with a connection `open` is in use, and
    /// a revoked tailnet node's row is the refusal itself, so neither's time runs out.
    fn over(&self, now: u64, open: bool) -> Option<&'static str> {
        match self.pending_until_ms {
            _ if self.refused || open => None,
            Some(until) if now >= until => Some("its pairing was never completed"),
            _ if now.saturating_sub(self.last_seen_ms) >= UNUSED_LIFE.as_millis() as u64 => Some("unused for 30 days"),
            _ => None,
        }
    }
}

impl Inner {
    /// Forget every row whose time is over, one in `held` having a connection open: the ids gone.
    fn drop_expired(&mut self, now: u64, held: &[String]) -> Vec<String> {
        let mut gone = Vec::new();
        let open = &self.open;
        self.devices.retain(|d| {
            let Some(why) = d.over(now, open.contains_key(&d.id) || held.contains(&d.id)) else { return true };
            tracing::info!(device = %d.id, name = %d.name, last_seen_ms = d.last_seen_ms, why, "device removed");
            gone.push(d.id.clone());
            false
        });
        gone
    }
}

#[derive(Default)]
struct Inner {
    devices: Vec<Device>,
    pending: Vec<Pending>,
    /// Open connections by device id.
    open: std::collections::HashMap<String, u32>,
    next: u64,
}

/// The paired devices and the pairing tokens not yet used.
pub struct Devices {
    path: PathBuf,
    inner: Mutex<Inner>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn random_hex() -> String {
    let mut raw = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .expect("the system's random source is readable");
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Equal strings, comparing every byte whatever the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

impl Devices {
    /// The devices saved in `dir`; a file that cannot be read pairs nobody and is logged.
    pub fn load(dir: &std::path::Path) -> Devices {
        let path = dir.join(FILE);
        let mut devices: Vec<Device> = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!(path = %path.display(), error = %e, "devices file unreadable; no device is paired");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        let next = devices
            .iter()
            .filter_map(|d| d.id.strip_prefix('d')?.parse::<u64>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        // A row with no recorded use starts its 30 days now.
        let now = now_ms();
        let mut undated = false;
        for device in devices.iter_mut().filter(|d| d.last_seen_ms == 0) {
            device.last_seen_ms = now;
            undated = true;
        }
        let mut inner = Inner {
            devices,
            next,
            ..Default::default()
        };
        let expired = !inner.drop_expired(now, &[]).is_empty();
        tracing::info!(count = inner.devices.len(), "paired devices loaded");
        let loaded = Devices {
            path,
            inner: Mutex::new(inner),
        };
        if undated || expired {
            loaded.save(&loaded.inner.lock().unwrap());
        }
        loaded
    }

    /// Record the use of every device with a connection open (a socket, or any other in `held`),
    /// then forget the rows whose time is over: the ids gone.
    pub fn sweep(&self, held: &[String]) -> Vec<String> {
        let mut inner = self.inner.lock().unwrap();
        let now = now_ms();
        let mut used = false;
        let Inner { devices, open, .. } = &mut *inner;
        let in_use = |d: &Device| open.contains_key(&d.id) || held.contains(&d.id);
        for device in devices.iter_mut().filter(|d| d.pending_until_ms.is_none() && in_use(d)) {
            if now.saturating_sub(device.last_seen_ms) >= SAVE_USE_EVERY.as_millis() as u64 {
                device.last_seen_ms = now;
                used = true;
            }
        }
        let gone = inner.drop_expired(now, held);
        if used || !gone.is_empty() {
            self.save(&inner);
        }
        gone
    }

    fn save(&self, inner: &Inner) -> bool {
        let part = self.path.with_extension("json.part");
        let text = serde_json::to_string_pretty(&inner.devices).expect("devices serialize");
        let written = crate::private_file::write_through(&part, &self.path, text.as_bytes());
        if let Err(e) = &written {
            tracing::error!(path = %self.path.display(), error = %e, "cannot save the paired devices");
        }
        written.is_ok()
    }

    /// A new token and when it stops working (unix ms).
    pub fn issue(&self) -> (String, u64) {
        let mut inner = self.inner.lock().unwrap();
        let now = Instant::now();
        inner.pending.retain(|p| p.until > now);
        if inner.pending.len() >= PENDING_LIMIT {
            inner.pending.remove(0);
        }
        let token = random_hex();
        inner.pending.push(Pending {
            token: token.clone(),
            until: now + TOKEN_LIFE,
        });
        (token, now_ms() + TOKEN_LIFE.as_millis() as u64)
    }

    /// Drop `token` if it is still waiting; a phone that presents it is refused. False when it
    /// was already used, expired or never issued.
    pub fn cancel(&self, token: &str) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.pending.len();
        inner.pending.retain(|p| !same(&p.token, token));
        inner.pending.len() != before
    }

    /// Spend `token`: the new device's id and its credential, or why the token is no good. A token
    /// is gone after one try that names it, right or wrong name aside.
    pub fn redeem(&self, token: &str, name: &str) -> Result<(String, String), &'static str> {
        let mut inner = self.inner.lock().unwrap();
        let now = Instant::now();
        let found = inner
            .pending
            .iter()
            .position(|p| same(&p.token, token))
            .map(|at| inner.pending.remove(at));
        let Some(found) = found else {
            return Err("that pairing token was not issued, or was already used");
        };
        if found.until <= now {
            return Err("that pairing token has expired");
        }
        let credential = random_hex();
        let id = format!("d{}", inner.next);
        inner.next += 1;
        let name = match name.trim() {
            "" => "Device",
            name => name,
        };
        let at = now_ms();
        inner.devices.push(Device {
            id: id.clone(),
            name: name.chars().take(80).collect(),
            hash: hash(&credential),
            node: None,
            refused: false,
            paired_ms: at,
            last_seen_ms: at,
            pending_until_ms: Some(at + (found.until - now).as_millis() as u64),
            push_token: None,
            activity_start: None,
            activities: BTreeMap::new(),
        });
        if !self.save(&inner) {
            // A device the daemon would forget at its next start is not paired.
            inner.devices.retain(|d| d.id != id);
            return Err(
                "the daemon could not save the paired device; check its instance directory",
            );
        }
        Ok((id, credential))
    }

    /// Give the client `name` on the tailnet node `node`, which Tailscale has already admitted,
    /// its device: the id and a fresh credential. One node runs several clients (the Mac app,
    /// `wheel`), each with its own device; a client seen before keeps its id, and every client of
    /// a revoked node is refused.
    pub fn enroll(&self, node: &str, name: &str) -> Result<(String, String), &'static str> {
        let mut inner = self.inner.lock().unwrap();
        let credential = random_hex();
        let at = now_ms();
        let before = inner.devices.clone();
        if inner.devices.iter().any(|d| d.refused && d.node.as_deref() == Some(node)) {
            return Err("this machine was revoked; run `wheel remote allow` on the server to let it back in");
        }
        let name: String = match name.trim() {
            "" => "Device",
            name => name,
        }
        .chars()
        .take(80)
        .collect();
        let id = match inner.devices.iter_mut().find(|d| d.node.as_deref() == Some(node) && d.name == name) {
            Some(device) => {
                device.hash = hash(&credential);
                device.last_seen_ms = at;
                if device.pending_until_ms.is_some() {
                    device.pending_until_ms = Some(at + TOKEN_LIFE.as_millis() as u64);
                }
                device.id.clone()
            }
            None => {
                let id = format!("d{}", inner.next);
                inner.next += 1;
                inner.devices.push(Device {
                    id: id.clone(),
                    name,
                    hash: hash(&credential),
                    node: Some(node.to_string()),
                    refused: false,
                    paired_ms: at,
                    last_seen_ms: at,
                    pending_until_ms: Some(at + TOKEN_LIFE.as_millis() as u64),
                    push_token: None,
                    activity_start: None,
                    activities: BTreeMap::new(),
                });
                id
            }
        };
        if !self.save(&inner) {
            inner.devices = before;
            return Err("the daemon could not save the device; check its instance directory");
        }
        Ok((id, credential))
    }

    /// The device `credential` belongs to: with `node`, the one that tailnet node was given; with
    /// none, one paired by a code. Neither kind's credential opens the other's listener. Presenting
    /// it is a use, and completes a pending pairing; a row whose time is over is refused here and
    /// removed by the next [`Devices::sweep`].
    pub fn authenticate(&self, credential: &str, node: Option<&str>) -> Option<String> {
        let wanted = hash(credential);
        let mut inner = self.inner.lock().unwrap();
        let now = now_ms();
        let mut changed = false;
        let Inner { devices, open, .. } = &mut *inner;
        let found = devices
            .iter_mut()
            .find(|d| !d.refused && d.node.as_deref() == node && same(&d.hash, &wanted))
            .filter(|d| d.over(now, open.contains_key(&d.id)).is_none())
            .map(|device| {
                changed = device.pending_until_ms.take().is_some();
                if now.saturating_sub(device.last_seen_ms) >= SAVE_USE_EVERY.as_millis() as u64 {
                    device.last_seen_ms = now;
                    changed = true;
                }
                device.id.clone()
            });
        if changed {
            self.save(&inner);
        }
        found
    }

    /// Whether `credential` opens any listener: a device's own, or one it did not come in on.
    pub fn issued(&self, credential: &str) -> bool {
        let wanted = hash(credential);
        self.inner.lock().unwrap().devices.iter().any(|d| same(&d.hash, &wanted))
    }

    /// The device's name, if it is still paired.
    pub fn name(&self, id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .devices
            .iter()
            .find(|d| d.id == id && !d.refused)
            .map(|d| d.name.clone())
    }

    /// Whether device `id` is still paired, and is tailnet node `node` when it came over the tailnet.
    pub(crate) fn holds(&self, id: &str, node: Option<&str>) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.devices.iter().any(|d| d.id == id && !d.refused && !d.hash.is_empty() && d.node.as_deref() == node)
    }

    /// Keep `token` as device `id`'s push token (`None` forgets it). False when no such device is
    /// paired or the file cannot be written.
    pub fn set_push_token(&self, id: &str, token: Option<String>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(device) = inner.devices.iter_mut().find(|d| d.id == id) else {
            return false;
        };
        if device.push_token == token {
            return true;
        }
        device.push_token = token;
        self.save(&inner)
    }

    /// Every paired device that has registered a push token: its id and the token.
    pub fn push_tokens(&self) -> Vec<(String, String)> {
        let inner = self.inner.lock().unwrap();
        inner
            .devices
            .iter()
            .filter_map(|d| Some((d.id.clone(), d.push_token.clone()?)))
            .collect()
    }

    /// Keep `token` as device `id`'s push-to-start token (no `session`), or as the token of its
    /// Live Activity for `session`; `None` forgets it. False when no such device is paired or the
    /// file cannot be written.
    pub fn set_activity_token(&self, id: &str, session: Option<&str>, token: Option<String>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(device) = inner.devices.iter_mut().find(|d| d.id == id) else {
            return false;
        };
        let changed = match (session, token) {
            (None, token) => std::mem::replace(&mut device.activity_start, token.clone()) != token,
            (Some(s), Some(t)) => device.activities.insert(s.to_string(), t.clone()).as_ref() != Some(&t),
            (Some(s), None) => device.activities.remove(s).is_some(),
        };
        !changed || self.save(&inner)
    }

    /// Every paired device's Live Activity tokens: its id, its push-to-start token and its
    /// running activities' tokens by session.
    pub fn activity_tokens(&self) -> Vec<(String, Option<String>, BTreeMap<String, String>)> {
        let inner = self.inner.lock().unwrap();
        inner
            .devices
            .iter()
            .filter(|d| d.activity_start.is_some() || !d.activities.is_empty())
            .map(|d| (d.id.clone(), d.activity_start.clone(), d.activities.clone()))
            .collect()
    }

    /// A connection of `id` opened.
    pub fn opened(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap();
        *inner.open.entry(id.to_string()).or_default() += 1;
        self.touch(&mut inner, id);
    }

    /// A connection of `id` closed.
    pub fn closed(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(n) = inner.open.get_mut(id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                inner.open.remove(id);
            }
        }
        self.touch(&mut inner, id);
    }

    fn touch(&self, inner: &mut Inner, id: &str) {
        if let Some(device) = inner.devices.iter_mut().find(|d| d.id == id) {
            device.last_seen_ms = now_ms();
            self.save(inner);
        }
    }

    /// Revoke `id`: the ids that stopped working, none when there is no such device. A paired
    /// device is forgotten. A tailnet device takes every client on its node with it, each kept as
    /// refused until [`Devices::allow`] lets the node back in.
    pub fn revoke(&self, id: &str) -> Vec<String> {
        let mut inner = self.inner.lock().unwrap();
        let Some(node) = inner.devices.iter().find(|d| d.id == id).map(|d| d.node.clone()) else {
            return Vec::new();
        };
        let gone = match node {
            Some(node) => {
                let mut gone = Vec::new();
                for device in inner.devices.iter_mut().filter(|d| d.node.as_deref() == Some(node.as_str())) {
                    device.refused = true;
                    device.hash.clear();
                    device.push_token = None;
                    device.activity_start = None;
                    device.activities.clear();
                    gone.push(device.id.clone());
                }
                gone
            }
            None => {
                inner.devices.retain(|d| d.id != id);
                vec![id.to_string()]
            }
        };
        for id in &gone {
            inner.open.remove(id);
        }
        self.save(&inner);
        gone
    }

    /// Lift the refusal of the node the revoked tailnet device `id` is on, forgetting its rows;
    /// false when `id` is not one.
    pub fn allow(&self, id: &str) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(node) = inner.devices.iter().find(|d| d.id == id && d.refused).and_then(|d| d.node.clone()) else {
            return false;
        };
        inner.devices.retain(|d| !(d.refused && d.node.as_deref() == Some(node.as_str())));
        self.save(&inner);
        true
    }

    /// Every paired device, newest pairing last.
    pub fn list(&self) -> Vec<DeviceInfo> {
        let inner = self.inner.lock().unwrap();
        inner
            .devices
            .iter()
            .map(|d| {
                let connected = inner.open.get(&d.id).copied().unwrap_or(0);
                DeviceInfo {
                    refused: d.refused,
                    id: d.id.clone(),
                    name: d.name.clone(),
                    paired_ms: d.paired_ms,
                    last_seen_ms: if connected > 0 {
                        now_ms()
                    } else {
                        d.last_seen_ms
                    },
                    connected,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_clients_on_one_node_keep_separate_credentials_and_are_revoked_together() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (app, app_key) = devices.enroll("nABC", "Wheel on mac").unwrap();
        let (cli, cli_key) = devices.enroll("nABC", "wheel CLI on mac").unwrap();
        assert_ne!(app, cli);
        assert_eq!(devices.authenticate(&app_key, Some("nABC")), Some(app.clone()));
        assert_eq!(devices.authenticate(&cli_key, Some("nABC")), Some(cli.clone()));
        assert_eq!(devices.revoke(&cli), [app.clone(), cli.clone()]);
        assert_eq!(devices.authenticate(&app_key, Some("nABC")), None);
        assert!(devices.enroll("nABC", "a new name").is_err());
        assert!(devices.allow(&app));
        assert!(devices.list().is_empty());
    }

    #[test]
    fn a_tailnet_node_keeps_its_device_and_a_revoked_one_stays_out_until_allowed() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (id, first) = devices.enroll("nABC", "phone").unwrap();
        let (again, second) = devices.enroll("nABC", "phone").unwrap();
        assert_eq!(id, again);
        assert_eq!(devices.authenticate(&first, Some("nABC")), None);
        assert_eq!(devices.authenticate(&second, Some("nABC")), Some(id.clone()));
        assert_eq!(devices.authenticate(&second, Some("nXYZ")), None, "a credential opens only its own node");
        assert_eq!(devices.authenticate(&second, None), None, "a tailnet credential opens no remote listener");
        assert!(devices.issued(&second), "and is known for a credential there");
        assert!(!devices.issued(&first) && !devices.issued("mine"));
        assert_eq!(devices.revoke(&id), [id.clone()]);
        assert_eq!(devices.authenticate(&second, Some("nABC")), None);
        assert!(Devices::load(&dir).enroll("nABC", "phone").is_err());
        assert_eq!(devices.revoke(&id), [id.clone()], "revoking twice");
        assert!(devices.list()[0].refused, "never lifts the refusal");
        assert!(devices.allow(&id));
        assert!(devices.list().is_empty());
        assert!(devices.enroll("nABC", "phone").is_ok());
    }

    const DAY: u64 = 24 * 60 * 60 * 1000;

    /// Set device `id`'s last use `days` days back.
    fn unused_for(devices: &Devices, id: &str, days: u64) {
        let mut inner = devices.inner.lock().unwrap();
        inner.devices.iter_mut().find(|d| d.id == id).unwrap().last_seen_ms = now_ms() - days * DAY;
    }

    #[test]
    fn a_credential_unused_for_30_days_is_refused_and_its_device_removed() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (token, _) = devices.issue();
        let (id, credential) = devices.redeem(&token, "phone").unwrap();
        assert!(devices.authenticate(&credential, None).is_some());
        unused_for(&devices, &id, 29);
        assert_eq!(devices.authenticate(&credential, None), Some(id.clone()));
        assert!(devices.list()[0].last_seen_ms > now_ms() - DAY, "presenting it is a use");
        unused_for(&devices, &id, 30);
        assert_eq!(devices.authenticate(&credential, None), None);
        assert_eq!(devices.sweep(&[]), [id]);
        assert!(devices.list().is_empty());
        assert!(!devices.issued(&credential));
        assert!(Devices::load(&dir).list().is_empty(), "the removal was saved");
    }

    #[test]
    fn a_device_connected_for_over_30_days_stays_and_its_use_is_saved() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (id, credential) = devices.enroll("nABC", "phone").unwrap();
        devices.opened(&id);
        unused_for(&devices, &id, 40);
        assert!(devices.sweep(&[]).is_empty());
        // wheeld killed with the connection still open: the saved last use is the sweep's.
        assert_eq!(Devices::load(&dir).authenticate(&credential, Some("nABC")), Some(id));
    }

    #[test]
    fn a_row_with_no_recorded_use_is_kept_at_the_first_start_and_dated_then() {
        let dir = crate::test_support::scratch();
        std::fs::write(dir.join(FILE), r#"[{"id":"d1","name":"old","hash":"00","paired_ms":1}]"#).unwrap();
        let devices = Devices::load(&dir);
        assert!(devices.sweep(&[]).is_empty());
        assert!(devices.list()[0].last_seen_ms > now_ms() - DAY);
        assert!(std::fs::read_to_string(dir.join(FILE)).unwrap().contains("last_seen_ms"));
    }

    #[test]
    fn a_revoked_tailnet_node_is_not_let_back_in_by_the_30_days() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (id, _) = devices.enroll("nABC", "phone").unwrap();
        devices.revoke(&id);
        unused_for(&devices, &id, 400);
        assert!(devices.sweep(&[]).is_empty());
        assert!(devices.enroll("nABC", "phone").is_err());
    }

    #[test]
    fn a_pairing_never_completed_goes_with_its_tokens_life_and_a_completed_one_stays() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let pair = || devices.redeem(&devices.issue().0, "phone").unwrap();
        let ((lost, lost_key), (held, held_key), (open, _)) = (pair(), pair(), pair());
        assert!(devices.authenticate(&held_key, None).is_some());
        devices.opened(&open);
        assert!(devices.sweep(&[]).is_empty(), "the token's life is not over");
        for device in devices.inner.lock().unwrap().devices.iter_mut() {
            if let Some(until) = &mut device.pending_until_ms {
                *until -= TOKEN_LIFE.as_millis() as u64;
            }
        }
        assert_eq!(devices.sweep(&[]), std::slice::from_ref(&lost), "an open pairing connection keeps its row");
        assert_eq!(devices.authenticate(&lost_key, None), None);
        assert_eq!(devices.authenticate(&held_key, None), Some(held));
        devices.closed(&open);
        assert_eq!(devices.sweep(&[]), [open]);
    }

    #[test]
    fn a_token_pairs_one_device_once() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (token, _) = devices.issue();
        let (id, credential) = devices.redeem(&token, "Pierce's iPhone").unwrap();
        assert_eq!(devices.authenticate(&credential, None), Some(id.clone()));
        assert!(devices.redeem(&token, "Another phone").is_err());
        assert_eq!(devices.list().len(), 1);
        assert_eq!(devices.name(&id).as_deref(), Some("Pierce's iPhone"));
    }

    #[test]
    fn a_push_token_is_kept_with_its_device_and_leaves_with_it() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (token, _) = devices.issue();
        let (id, _) = devices.redeem(&token, "phone").unwrap();
        assert!(devices.push_tokens().is_empty());
        assert!(devices.set_push_token(&id, Some("ab12".into())));
        assert!(!devices.set_push_token("d99", Some("ff".into())));
        assert_eq!(Devices::load(&dir).push_tokens(), vec![(id.clone(), "ab12".to_string())]);
        assert!(devices.set_push_token(&id, None));
        assert!(Devices::load(&dir).push_tokens().is_empty());
    }

    #[test]
    fn live_activity_tokens_are_kept_per_session_and_forgotten_one_by_one() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (token, _) = devices.issue();
        let (id, _) = devices.redeem(&token, "phone").unwrap();
        assert!(devices.activity_tokens().is_empty());
        assert!(devices.set_activity_token(&id, None, Some("aa".into())));
        assert!(devices.set_activity_token(&id, Some("s1"), Some("bb".into())));
        assert!(devices.set_activity_token(&id, Some("s2"), Some("cc".into())));
        assert!(!devices.set_activity_token("d99", None, Some("ff".into())));
        let kept = Devices::load(&dir).activity_tokens();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].1.as_deref(), Some("aa"));
        assert_eq!(kept[0].2.get("s1").map(String::as_str), Some("bb"));
        assert!(devices.set_activity_token(&id, Some("s1"), None));
        let kept = Devices::load(&dir).activity_tokens();
        assert_eq!(kept[0].2.keys().collect::<Vec<_>>(), vec!["s2"]);
    }

    #[test]
    fn an_expired_token_is_refused_and_spent() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (token, _) = devices.issue();
        devices.inner.lock().unwrap().pending[0].until = Instant::now() - Duration::from_secs(1);
        assert_eq!(
            devices.redeem(&token, "late"),
            Err("that pairing token has expired")
        );
        assert!(devices.list().is_empty());
    }

    #[test]
    fn a_credential_survives_a_restart_and_a_revoke_ends_only_that_device() {
        let dir = crate::test_support::scratch();
        let devices = Devices::load(&dir);
        let (a, b) = (devices.issue().0, devices.issue().0);
        let (first, first_credential) = devices.redeem(&a, "one").unwrap();
        let (_, second_credential) = devices.redeem(&b, "two").unwrap();
        let again = Devices::load(&dir);
        assert_eq!(again.authenticate(&first_credential, None), Some(first.clone()));
        assert_eq!(again.revoke(&first), [first.clone()]);
        assert_eq!(again.authenticate(&first_credential, None), None);
        assert!(again.authenticate(&second_credential, None).is_some());
        assert!(again.revoke(&first).is_empty());
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(
            !text.contains(&second_credential),
            "the file holds the credential itself"
        );
    }
}
