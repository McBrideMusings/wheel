//! A plugin pane's device-local store: the values `wheel.local.put` saves stay on this Mac and never reach wheeld, so a
//! second device showing the same pane keeps its own. A value is keyed by the server, the plugin, the pane and the
//! script's key, and lives in `local-store.json` beside the client's other settings.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::Value as Json;

/// The feed and actions a pane's `reads` and `actions` need not list: they are answered here, never by wheeld.
pub(super) const FEED: &str = "wheel.local";
pub(super) const PUT: &str = "wheel.local.put";
pub(super) const DELETE: &str = "wheel.local.delete";

/// Where a pane's values are kept: its server, its plugin and its id.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Owner {
    pub server: String,
    pub plugin: String,
    pub pane: String,
}

impl Owner {
    fn prefix(&self) -> String {
        format!("{}\u{1f}{}\u{1f}{}\u{1f}", self.server, self.plugin, self.pane)
    }
}

#[derive(Default)]
pub(super) struct LocalStore {
    path: Option<PathBuf>,
    values: BTreeMap<String, Json>,
}

impl LocalStore {
    pub(super) fn at(path: PathBuf) -> Self {
        let values = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        LocalStore { path: Some(path), values }
    }

    pub(super) fn get(&self, owner: &Owner, key: &str) -> Option<Json> {
        self.values.get(&format!("{}{key}", owner.prefix())).cloned()
    }

    pub(super) fn put(&mut self, owner: &Owner, key: &str, value: Json) {
        self.values.insert(format!("{}{key}", owner.prefix()), value);
        self.save();
    }

    /// Whether `key` held a value.
    pub(super) fn delete(&mut self, owner: &Owner, key: &str) -> bool {
        let had = self.values.remove(&format!("{}{key}", owner.prefix())).is_some();
        if had {
            self.save();
        }
        had
    }

    /// Every value of a pane that is gone.
    pub(super) fn forget(&mut self, owner: &Owner) {
        let prefix = owner.prefix();
        let before = self.values.len();
        self.values.retain(|k, _| !k.starts_with(&prefix));
        if self.values.len() != before {
            self.save();
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(path));
        let tmp = path.with_extension("json.tmp");
        if serde_json::to_vec(&self.values).ok().is_some_and(|b| std::fs::write(&tmp, b).is_ok()) {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

static STORE: Mutex<Option<LocalStore>> = Mutex::new(None);

/// The process's store: one file, shared by every window, loaded on first use. A test run keeps it in memory.
pub(super) fn with<R>(f: impl FnOnce(&mut LocalStore) -> R) -> R {
    let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let store = guard.get_or_insert_with(|| {
        if cfg!(test) {
            return LocalStore::default();
        }
        let home = std::env::var_os("HOME").unwrap_or_default();
        LocalStore::at(PathBuf::from(home).join("Library/Application Support/wheel-gpui/local-store.json"))
    });
    f(store)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn owner(server: &str, pane: &str) -> Owner {
        Owner { server: server.into(), plugin: "moonlight".into(), pane: pane.into() }
    }

    #[test]
    fn values_are_kept_per_server_and_pane_and_survive_a_reload() {
        let path = std::env::temp_dir().join(format!("wheel-local-store-{}.json", std::process::id()));
        let mut s = LocalStore::at(path.clone());
        s.put(&owner("a", "p1"), "pos", json!({"x": 1}));
        s.put(&owner("b", "p1"), "pos", json!({"x": 2}));
        assert_eq!(LocalStore::at(path.clone()).get(&owner("a", "p1"), "pos"), Some(json!({"x": 1})), "read back from the file");
        assert_eq!(s.get(&owner("b", "p1"), "pos"), Some(json!({"x": 2})), "another server's pane has its own");
        assert!(s.delete(&owner("a", "p1"), "pos") && !s.delete(&owner("a", "p1"), "pos"));
        s.forget(&owner("b", "p1"));
        assert_eq!(s.get(&owner("b", "p1"), "pos"), None);
        let _ = std::fs::remove_file(path);
    }
}
