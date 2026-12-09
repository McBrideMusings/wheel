//! Plugin storage (ADR-0071): one SQLite file per wheeld, in WAL mode, that only wheeld opens.
//! A plugin saves named JSON values in a scope (a pane, a space, a folder or the plugin itself);
//! a write replaces the value its key held, and nothing keeps history.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use wheel_proto::{StoreEntry, StoreScope, StoreUsageRow};

/// The store's file in wheeld's instance directory.
pub(crate) const FILE: &str = "store.sqlite";
/// The largest value saved, as JSON text.
pub(crate) const MAX_VALUE: usize = 1 << 20;
/// The longest key.
pub(crate) const MAX_KEY: usize = 1024;
/// A list's page when the caller names none, and the most it may ask for.
pub(crate) const PAGE: u32 = 50;
pub(crate) const MAX_PAGE: u32 = 500;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS store_values (
    plugin TEXT NOT NULL,
    scope TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    secret INTEGER NOT NULL DEFAULT 0,
    delete_after INTEGER,
    updated INTEGER NOT NULL,
    PRIMARY KEY (plugin, scope, scope_id, key)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS store_values_newest
    ON store_values (plugin, scope, scope_id, updated DESC, key DESC);
CREATE INDEX IF NOT EXISTS store_values_expiry
    ON store_values (delete_after) WHERE delete_after IS NOT NULL;
";

/// Which plugin's values, in which scope: every call names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Slot {
    pub plugin: String,
    pub scope: StoreScope,
    pub scope_id: String,
}

impl Slot {
    /// The slot a call names. A `plugin` scope's id is the plugin's own, so `scope_id` must be
    /// absent or equal to it; every other scope needs one.
    pub(crate) fn new(plugin: &str, scope: StoreScope, scope_id: Option<&str>) -> Result<Slot, String> {
        let named = |why: String| format!("plugin {plugin:?}, scope {}: {why}", scope.as_str());
        if plugin.is_empty() {
            return Err(named("no plugin named".into()));
        }
        let scope_id = match (scope, scope_id) {
            (StoreScope::Plugin, None) => plugin.to_string(),
            (StoreScope::Plugin, Some(id)) if id == plugin => id.to_string(),
            (StoreScope::Plugin, Some(id)) => {
                return Err(named(format!("a plugin scope's id is the plugin's own, not {id:?}")))
            }
            (_, Some(id)) if !id.is_empty() => id.to_string(),
            (_, _) => return Err(named("no scope id named".into())),
        };
        Ok(Slot { plugin: plugin.to_string(), scope, scope_id })
    }

    /// How a refusal names this slot and `key`.
    pub(crate) fn refuse(&self, key: &str, why: impl std::fmt::Display) -> String {
        format!(
            "plugin {:?}, scope {} {:?}, key {key:?}: {why}",
            self.plugin,
            self.scope.as_str(),
            self.scope_id
        )
    }
}

/// `entry` as a client or a pane may see it: a secret value is withheld.
pub(crate) fn withhold_secret(mut entry: StoreEntry) -> StoreEntry {
    if entry.secret {
        entry.value = serde_json::Value::Null;
    }
    entry
}

pub(crate) struct Store {
    conn: Mutex<Connection>,
}

/// Work for the store's thread.
pub(crate) type Job = Box<dyn FnOnce(&Store) + Send>;

/// The one thread that runs every store op, in the order they were queued, so the ops a
/// connection sends run in the order it sent them, off the async runtime's threads.
pub(crate) struct Queue {
    tx: std::sync::mpsc::SyncSender<Job>,
}

/// The most ops waiting for the store's thread; one more is refused, so a client sending
/// faster than SQLite writes cannot grow wheeld's memory without end.
pub(crate) const QUEUE: usize = 1024;

impl Queue {
    pub(crate) fn start(store: Store) -> Result<Queue, String> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Job>(QUEUE);
        std::thread::Builder::new()
            .name("wheel-store".into())
            .spawn(move || {
                for job in rx {
                    // A panic in one op must not end the thread every later op needs.
                    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&store)));
                    if ran.is_err() {
                        tracing::error!("a store op panicked; the store goes on");
                    }
                }
            })
            .map_err(|e| format!("cannot start the store's thread: {e}"))?;
        Ok(Queue { tx })
    }

    /// Queue `job`, or say why it was not queued.
    pub(crate) fn run(&self, job: Job) -> Result<(), String> {
        self.tx.try_send(job).map_err(|e| match e {
            std::sync::mpsc::TrySendError::Full(_) => format!("plugin storage is busy: {QUEUE} ops are waiting"),
            std::sync::mpsc::TrySendError::Disconnected(_) => "plugin storage stopped: its thread is gone".into(),
        })
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis() as u64
}

fn scope_of(name: &str) -> Option<StoreScope> {
    Some(match name {
        "pane" => StoreScope::Pane,
        "space" => StoreScope::Space,
        "folder" => StoreScope::Folder,
        "plugin" => StoreScope::Plugin,
        _ => return None,
    })
}

/// A list cursor: the last entry's updated time and key, so the next page starts after it.
fn cursor_of(entry: &StoreEntry) -> String {
    format!("{}:{}", entry.updated, entry.key)
}

fn parse_cursor(cursor: &str) -> Option<(i64, &str)> {
    let (updated, key) = cursor.split_once(':')?;
    Some((updated.parse().ok()?, key))
}

impl Store {
    /// Open (creating) the store at `path` in WAL mode, waiting up to 5 s on another
    /// connection's lock rather than failing.
    pub(crate) fn open(path: &Path) -> Result<Store, String> {
        let conn = Connection::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        let mode: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .map_err(|e| format!("cannot set WAL on {}: {e}", path.display()))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(format!("{} would not take WAL mode (it is in {mode})", path.display()));
        }
        conn.execute_batch("PRAGMA synchronous=NORMAL;")
            .and_then(|()| conn.execute_batch(SCHEMA))
            .map_err(|e| format!("cannot set up {}: {e}", path.display()))?;
        Ok(Store { conn: Mutex::new(conn) })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Save `value` under `key`, replacing what was there.
    pub(crate) fn put(
        &self,
        slot: &Slot,
        key: &str,
        value: &serde_json::Value,
        secret: bool,
        delete_after_secs: Option<u64>,
    ) -> Result<(), String> {
        if key.is_empty() {
            return Err(slot.refuse(key, "no key named"));
        }
        if key.len() > MAX_KEY {
            return Err(slot.refuse(key, format!("the key is longer than {MAX_KEY} bytes")));
        }
        let text = serde_json::to_string(value).map_err(|e| slot.refuse(key, e))?;
        if text.len() > MAX_VALUE {
            return Err(slot.refuse(key, format!("the value is {} bytes, over {MAX_VALUE}", text.len())));
        }
        let now = now_ms();
        let delete_after = delete_after_secs
            .map(|secs| i64::try_from(now.saturating_add(secs.saturating_mul(1000))).unwrap_or(i64::MAX));
        self.conn()
            .execute(
                "INSERT INTO store_values (plugin, scope, scope_id, key, value, secret, delete_after, updated)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (plugin, scope, scope_id, key) DO UPDATE SET
                    value = excluded.value, secret = excluded.secret,
                    delete_after = excluded.delete_after, updated = excluded.updated",
                params![slot.plugin, slot.scope.as_str(), slot.scope_id, key, text, secret, delete_after, now as i64],
            )
            .map_err(|e| slot.refuse(key, e))?;
        Ok(())
    }

    fn entry(row: &rusqlite::Row) -> rusqlite::Result<(String, String, bool, Option<i64>, i64)> {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
    }

    fn to_entry(
        slot: &Slot,
        (key, text, secret, delete_after, updated): (String, String, bool, Option<i64>, i64),
    ) -> Result<StoreEntry, String> {
        let value = serde_json::from_str(&text).map_err(|e| slot.refuse(&key, format!("stored value is not JSON: {e}")))?;
        Ok(StoreEntry {
            key,
            value,
            secret,
            delete_after: delete_after.map(|ms| ms as u64),
            updated: updated as u64,
        })
    }

    /// The value under `key`, unless none is saved or it is past its delete-after time.
    pub(crate) fn get(&self, slot: &Slot, key: &str) -> Result<Option<StoreEntry>, String> {
        let row = self
            .conn()
            .query_row(
                "SELECT key, value, secret, delete_after, updated FROM store_values
                 WHERE plugin = ?1 AND scope = ?2 AND scope_id = ?3 AND key = ?4
                   AND (delete_after IS NULL OR delete_after > ?5)",
                params![slot.plugin, slot.scope.as_str(), slot.scope_id, key, now_ms() as i64],
                Self::entry,
            )
            .optional()
            .map_err(|e| slot.refuse(key, e))?;
        row.map(|row| Self::to_entry(slot, row)).transpose()
    }

    /// The values whose keys start with `prefix`, newest first, `limit` of them after `cursor`,
    /// and the cursor for the page after, none on the last.
    pub(crate) fn list(
        &self,
        slot: &Slot,
        prefix: &str,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<(Vec<StoreEntry>, Option<String>), String> {
        let limit = limit.unwrap_or(PAGE).clamp(1, MAX_PAGE);
        let (after_updated, after_key) = match cursor {
            Some(c) => parse_cursor(c).ok_or_else(|| slot.refuse(prefix, format!("{c:?} is not a store cursor")))?,
            None => (i64::MAX, ""),
        };
        let conn = self.conn();
        let mut stmt = conn
            .prepare_cached(
                "SELECT key, value, secret, delete_after, updated FROM store_values
                 WHERE plugin = ?1 AND scope = ?2 AND scope_id = ?3
                   AND substr(key, 1, length(?4)) = ?4
                   AND (delete_after IS NULL OR delete_after > ?5)
                   AND (updated < ?6 OR (updated = ?6 AND (?7 = '' OR key < ?7)))
                 ORDER BY updated DESC, key DESC
                 LIMIT ?8",
            )
            .map_err(|e| slot.refuse(prefix, e))?;
        let rows = stmt
            .query_map(
                params![
                    slot.plugin,
                    slot.scope.as_str(),
                    slot.scope_id,
                    prefix,
                    now_ms() as i64,
                    after_updated,
                    after_key,
                    limit as i64 + 1
                ],
                Self::entry,
            )
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(|e| slot.refuse(prefix, e))?;
        let mut entries = rows
            .into_iter()
            .map(|row| Self::to_entry(slot, row))
            .collect::<Result<Vec<_>, _>>()?;
        let more = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        let next = more.then(|| entries.last().map(cursor_of)).flatten();
        Ok((entries, next))
    }

    /// Delete the value under `key`; true when one was there.
    pub(crate) fn delete(&self, slot: &Slot, key: &str) -> Result<bool, String> {
        let n = self
            .conn()
            .execute(
                "DELETE FROM store_values WHERE plugin = ?1 AND scope = ?2 AND scope_id = ?3 AND key = ?4",
                params![slot.plugin, slot.scope.as_str(), slot.scope_id, key],
            )
            .map_err(|e| slot.refuse(key, e))?;
        Ok(n > 0)
    }

    /// Delete every value past its delete-after time; returns how many went.
    /// Delete every plugin's values in one scope (a closed pane's, a deleted space's); returns how
    /// many went.
    pub(crate) fn forget_scope(&self, scope: StoreScope, scope_id: &str) -> Result<usize, String> {
        self.conn()
            .execute(
                "DELETE FROM store_values WHERE scope = ?1 AND scope_id = ?2",
                params![scope.as_str(), scope_id],
            )
            .map_err(|e| format!("scope {} {scope_id:?}: cannot delete its values: {e}", scope.as_str()))
    }

    /// Every slot of `plugin` that holds a value.
    pub(crate) fn slots_of(&self, plugin: &str) -> Result<Vec<Slot>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare_cached("SELECT DISTINCT scope, scope_id FROM store_values WHERE plugin = ?1")
            .map_err(|e| format!("plugin {plugin:?}: cannot list its slots: {e}"))?;
        let rows = stmt
            .query_map(params![plugin], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(|e| format!("plugin {plugin:?}: cannot list its slots: {e}"))?;
        Ok(rows
            .into_iter()
            .filter_map(|(scope, scope_id)| {
                let scope = serde_json::from_value(serde_json::Value::String(scope)).ok()?;
                Some(Slot { plugin: plugin.to_string(), scope, scope_id })
            })
            .collect())
    }

    /// Delete every value in `slot`; returns how many went.
    pub(crate) fn forget_slot(&self, slot: &Slot) -> Result<usize, String> {
        self.conn()
            .execute(
                "DELETE FROM store_values WHERE plugin = ?1 AND scope = ?2 AND scope_id = ?3",
                params![slot.plugin, slot.scope.as_str(), slot.scope_id],
            )
            .map_err(|e| slot.refuse("", format!("cannot delete its values: {e}")))
    }

    pub(crate) fn sweep(&self) -> Result<usize, String> {
        self.conn()
            .execute(
                "DELETE FROM store_values WHERE delete_after IS NOT NULL AND delete_after <= ?1",
                params![now_ms() as i64],
            )
            .map_err(|e| format!("store sweep: {e}"))
    }

    /// Values and their bytes for each plugin, scope and scope id (one plugin's when named),
    /// after a sweep so expired values do not count.
    pub(crate) fn usage(&self, plugin: Option<&str>) -> Result<Vec<StoreUsageRow>, String> {
        self.sweep()?;
        let conn = self.conn();
        let mut stmt = conn
            .prepare_cached(
                "SELECT plugin, scope, scope_id, count(*), sum(length(CAST(value AS BLOB)))
                 FROM store_values WHERE ?1 IS NULL OR plugin = ?1
                 GROUP BY plugin, scope, scope_id ORDER BY plugin, scope, scope_id",
            )
            .map_err(|e| format!("store usage: {e}"))?;
        let rows = stmt
            .query_map(params![plugin], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(|e| format!("store usage: {e}"))?;
        Ok(rows
            .into_iter()
            .filter_map(|(plugin, scope, scope_id, values, bytes)| {
                Some(StoreUsageRow {
                    plugin,
                    scope: scope_of(&scope)?,
                    scope_id,
                    values: values as u64,
                    bytes: bytes as u64,
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join(FILE)).unwrap();
        (dir, store)
    }

    fn pane(plugin: &str, id: &str) -> Slot {
        Slot::new(plugin, StoreScope::Pane, Some(id)).unwrap()
    }

    #[test]
    fn a_second_write_replaces_the_first() {
        let (_dir, store) = store();
        let slot = pane("counter", "p1");
        store.put(&slot, "n", &json!(1), false, None).unwrap();
        store.put(&slot, "n", &json!(7), false, None).unwrap();
        assert_eq!(store.get(&slot, "n").unwrap().unwrap().value, json!(7));
        let (all, _) = store.list(&slot, "", None, None).unwrap();
        assert_eq!(all.len(), 1);
        let usage = store.usage(None).unwrap();
        assert_eq!(usage.len(), 1);
        assert_eq!((usage[0].values, usage[0].bytes), (1, 1));
    }

    #[test]
    fn a_list_by_prefix_is_newest_first_a_page_at_a_time() {
        let (_dir, store) = store();
        let slot = Slot::new("feed", StoreScope::Plugin, None).unwrap();
        for i in 0..5 {
            store.put(&slot, &format!("post/{i}"), &json!(i), false, None).unwrap();
            std::thread::sleep(Duration::from_millis(2));
        }
        store.put(&slot, "other", &json!("x"), false, None).unwrap();
        let (page, cursor) = store.list(&slot, "post/", Some(2), None).unwrap();
        assert_eq!(page.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["post/4", "post/3"]);
        let (page, cursor) = store.list(&slot, "post/", Some(2), cursor.as_deref()).unwrap();
        assert_eq!(page.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["post/2", "post/1"]);
        let (page, cursor) = store.list(&slot, "post/", Some(2), cursor.as_deref()).unwrap();
        assert_eq!(page.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["post/0"]);
        assert_eq!(cursor, None);
    }

    #[test]
    fn entries_written_in_one_millisecond_page_by_key() {
        let (_dir, store) = store();
        let slot = pane("p", "1");
        for key in ["a", "b", "c"] {
            store.put(&slot, key, &json!(0), false, None).unwrap();
        }
        store.conn().execute("UPDATE store_values SET updated = 5", []).unwrap();
        let (first, cursor) = store.list(&slot, "", Some(2), None).unwrap();
        let (rest, end) = store.list(&slot, "", Some(2), cursor.as_deref()).unwrap();
        let keys: Vec<_> = first.iter().chain(&rest).map(|e| e.key.clone()).collect();
        assert_eq!(keys, ["c", "b", "a"]);
        assert_eq!(end, None);
    }

    #[test]
    fn a_value_past_its_delete_after_time_is_gone_after_a_sweep() {
        let (_dir, store) = store();
        let slot = pane("p", "1");
        store.put(&slot, "old", &json!(1), false, Some(0)).unwrap();
        store.put(&slot, "kept", &json!(2), false, Some(3600)).unwrap();
        assert_eq!(store.get(&slot, "old").unwrap(), None, "expired values never read back");
        assert_eq!(store.sweep().unwrap(), 1);
        let left: i64 = store.conn().query_row("SELECT count(*) FROM store_values", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 1);
        assert!(store.get(&slot, "kept").unwrap().unwrap().delete_after.is_some());
    }

    #[test]
    fn a_delete_after_past_the_end_of_time_keeps_the_value() {
        let (_dir, store) = store();
        let slot = pane("p", "1");
        store.put(&slot, "forever", &json!(1), false, Some(u64::MAX)).unwrap();
        assert_eq!(store.sweep().unwrap(), 0);
        assert_eq!(store.get(&slot, "forever").unwrap().unwrap().delete_after, Some(i64::MAX as u64));
    }

    #[test]
    fn the_queue_runs_jobs_in_the_order_they_were_queued() {
        let (_dir, store) = store();
        let queue = Queue::start(store).unwrap();
        let slot = pane("p", "1");
        for i in 0..200 {
            let slot = slot.clone();
            queue.run(Box::new(move |s| s.put(&slot, "n", &json!(i), false, None).unwrap())).unwrap();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        queue.run(Box::new(|_| panic!("one op fails"))).unwrap();
        queue.run(Box::new(move |s| tx.send(s.get(&slot, "n").unwrap().unwrap().value).unwrap())).unwrap();
        assert_eq!(rx.recv().unwrap(), json!(199), "a panicking op leaves the thread running");
    }

    #[test]
    fn one_plugins_get_never_returns_anothers_value() {
        let (_dir, store) = store();
        store.put(&pane("a", "p1"), "k", &json!("mine"), false, None).unwrap();
        assert_eq!(store.get(&pane("b", "p1"), "k").unwrap(), None);
        assert!(store.list(&pane("b", "p1"), "", None, None).unwrap().0.is_empty());
        assert!(!store.delete(&pane("b", "p1"), "k").unwrap());
        assert_eq!(store.get(&pane("a", "p1"), "k").unwrap().unwrap().value, json!("mine"));
    }

    #[test]
    fn usage_counts_values_and_bytes_per_plugin_and_scope() {
        let (_dir, store) = store();
        store.put(&pane("a", "p1"), "x", &json!("abc"), false, None).unwrap();
        store.put(&pane("a", "p1"), "y", &json!(12), false, None).unwrap();
        store.put(&Slot::new("b", StoreScope::Folder, Some("/tmp")).unwrap(), "z", &json!(true), false, None).unwrap();
        let rows = store.usage(None).unwrap();
        let got: Vec<_> = rows.iter().map(|r| (r.plugin.as_str(), r.scope, r.scope_id.as_str(), r.values, r.bytes)).collect();
        assert_eq!(got, [("a", StoreScope::Pane, "p1", 2, 7), ("b", StoreScope::Folder, "/tmp", 1, 4)]);
        assert_eq!(store.usage(Some("b")).unwrap().len(), 1);
        assert!(store.delete(&pane("a", "p1"), "x").unwrap());
        assert!(store.delete(&pane("a", "p1"), "y").unwrap());
        assert_eq!(store.usage(Some("a")).unwrap(), []);
    }

    #[test]
    fn refusals_name_the_plugin_scope_and_key() {
        let (_dir, store) = store();
        let err = store.put(&pane("counter", "p9"), "", &json!(1), false, None).unwrap_err();
        assert_eq!(err, r#"plugin "counter", scope pane "p9", key "": no key named"#);
        let big = json!("x".repeat(MAX_VALUE));
        let err = store.put(&pane("counter", "p9"), "n", &big, false, None).unwrap_err();
        assert!(err.starts_with(r#"plugin "counter", scope pane "p9", key "n": the value is"#), "{err}");
        assert!(Slot::new("counter", StoreScope::Pane, None).unwrap_err().contains("no scope id"));
        assert!(Slot::new("a", StoreScope::Plugin, Some("b")).is_err());
        assert_eq!(Slot::new("a", StoreScope::Plugin, None).unwrap().scope_id, "a");
    }

    #[test]
    fn eight_writers_and_four_readers_share_one_file_without_a_lock_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join(FILE));
        Store::open(&path).unwrap();
        let threads: Vec<_> = (0..12)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || -> Result<usize, String> {
                    // Each thread its own connection, as separate processes would be.
                    let store = Store::open(&path)?;
                    let slot = pane("load", &format!("w{}", t % 8));
                    let mut done = 0;
                    for i in 0..300 {
                        if t < 8 {
                            store.put(&slot, &format!("k{}", i % 50), &json!(i), false, None)?;
                        } else {
                            store.list(&pane("load", &format!("w{}", i % 8)), "k", Some(20), None)?;
                        }
                        done += 1;
                    }
                    Ok(done)
                })
            })
            .collect();
        let done: usize = threads.into_iter().map(|t| t.join().unwrap().unwrap()).sum();
        assert_eq!(done, 12 * 300);
        let store = Store::open(&path).unwrap();
        let usage = store.usage(Some("load")).unwrap();
        assert_eq!(usage.iter().map(|r| r.values).sum::<u64>(), 8 * 50);
    }
}
