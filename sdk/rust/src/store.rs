//! A typed client for `wheeld`'s plugin store (ADR-0071), over `wheel/call`. The backend's
//! manifest must name `store` in `[backend] needs`. Every call is the backend's own plugin's:
//! several processes of one plugin read and write the same values.
//!
//! ```no_run
//! # async fn demo(peer: wheel_plugin_sdk::Peer) -> Result<(), wheel_plugin_sdk::CallError> {
//! use wheel_plugin_sdk::store::Scope;
//! use wheel_plugin_sdk::serde_json::json;
//! let store = peer.store();
//! store.put(&Scope::Plugin, "count", &json!(7)).await?;
//! let count = store.get(&Scope::Plugin, "count").await?.map(|e| e.value);
//! # Ok(()) }
//! ```

use std::future::Future;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::{CallError, Peer};

/// What carries a `wheel/call`: the backend's [`Peer`], or a stand-in in a test.
pub trait Caller {
    fn call(&self, method: &str, args: Value) -> impl Future<Output = Result<Value, CallError>> + Send;
}

impl Caller for Peer {
    fn call(&self, method: &str, args: Value) -> impl Future<Output = Result<Value, CallError>> + Send {
        Peer::call(self, method, args)
    }
}

/// Where a value lives: a pane's, a space's or a folder's (each by its id or path), or the
/// plugin's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Pane(String),
    Space(String),
    Folder(String),
    Plugin,
}

impl Scope {
    fn args(&self) -> Value {
        match self {
            Scope::Pane(id) => json!({"scope": "pane", "scope_id": id}),
            Scope::Space(id) => json!({"scope": "space", "scope_id": id}),
            Scope::Folder(path) => json!({"scope": "folder", "scope_id": path}),
            Scope::Plugin => json!({"scope": "plugin"}),
        }
    }
}

/// One stored value. Times are Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Entry {
    pub key: String,
    pub value: Value,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub delete_after: Option<u64>,
    pub updated: u64,
}

/// A page of a list, newest first, and the cursor of the next page.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub cursor: Option<String>,
}

/// A file attached to a value: the backend appends to `path`; a client reads `url` from
/// `wheeld` over HTTP, with range requests and its token.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AttachedFile {
    pub name: String,
    pub path: PathBuf,
    pub url: String,
}

/// A file attached to a value and its bytes now.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FileInfo {
    pub name: String,
    pub bytes: u64,
    pub url: String,
}

/// How a value is saved: secret (read back only by its backend) and when it is deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Put {
    pub secret: bool,
    pub delete_after_secs: Option<u64>,
}

/// The plugin store, through `caller`.
#[derive(Clone)]
pub struct Store<C = Peer> {
    caller: C,
}

impl Peer {
    /// The plugin store, through this connection.
    pub fn store(&self) -> Store<Peer> {
        Store::new(self.clone())
    }
}

fn with(scope: &Scope, extra: Value) -> Value {
    let mut args = scope.args();
    if let (Some(args), Value::Object(extra)) = (args.as_object_mut(), extra) {
        args.extend(extra);
    }
    args
}

fn parse<T: for<'de> Deserialize<'de>>(method: &str, value: Value) -> Result<T, CallError> {
    serde_json::from_value(value)
        .map_err(|e| CallError { code: -32603, message: format!("{method}: unexpected answer: {e}") })
}

impl<C: Caller> Store<C> {
    pub fn new(caller: C) -> Self {
        Store { caller }
    }

    /// Save `value` under `key`, replacing what was there.
    pub async fn put(&self, scope: &Scope, key: &str, value: &Value) -> Result<(), CallError> {
        self.put_with(scope, key, value, Put::default()).await
    }

    /// Save `value` under `key` as `how` says.
    pub async fn put_with(&self, scope: &Scope, key: &str, value: &Value, how: Put) -> Result<(), CallError> {
        let args = with(
            scope,
            json!({"key": key, "value": value, "secret": how.secret, "delete_after": how.delete_after_secs}),
        );
        self.caller.call("store.put", args).await.map(|_| ())
    }

    /// The value under `key`, secret ones included; None when nothing is stored there.
    pub async fn get(&self, scope: &Scope, key: &str) -> Result<Option<Entry>, CallError> {
        let got = self.caller.call("store.get", with(scope, json!({"key": key}))).await?;
        parse("store.get", got)
    }

    /// A page of the values whose keys start with `prefix`, newest first; `cursor` is the last
    /// page's.
    pub async fn list(
        &self,
        scope: &Scope,
        prefix: &str,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Page, CallError> {
        let args = with(scope, json!({"prefix": prefix, "limit": limit, "cursor": cursor}));
        parse("store.list", self.caller.call("store.list", args).await?)
    }

    /// Delete the value under `key` and its files; whether one was there.
    pub async fn delete(&self, scope: &Scope, key: &str) -> Result<bool, CallError> {
        let done = self.caller.call("store.delete", with(scope, json!({"key": key}))).await?;
        Ok(done.get("deleted").and_then(Value::as_bool).unwrap_or(false))
    }

    /// Attach the file `name` to the value under `key` (empty when new) and say where it is.
    pub async fn file(&self, scope: &Scope, key: &str, name: &str) -> Result<AttachedFile, CallError> {
        let args = with(scope, json!({"key": key, "name": name}));
        parse("store.file", self.caller.call("store.file", args).await?)
    }

    /// The files attached to the value under `key`.
    pub async fn files(&self, scope: &Scope, key: &str) -> Result<Vec<FileInfo>, CallError> {
        let got = self.caller.call("store.files", with(scope, json!({"key": key}))).await?;
        parse("store.files", got.get("files").cloned().unwrap_or(json!([])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// A stand-in for `wheeld` that keeps values by scope and key, as `store.*` answers them.
    #[derive(Default)]
    struct Fake {
        values: Mutex<BTreeMap<(String, String), (Value, u64)>>,
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl Caller for &Fake {
        fn call(&self, method: &str, args: Value) -> impl Future<Output = Result<Value, CallError>> + Send {
            self.calls.lock().unwrap().push((method.to_string(), args.clone()));
            let scope = format!("{}/{}", args["scope"], args["scope_id"]);
            let key = args["key"].as_str().unwrap_or_default().to_string();
            let mut values = self.values.lock().unwrap();
            let answer = match method {
                "store.put" => {
                    let n = values.len() as u64 + 1;
                    values.insert((scope, key.clone()), (args["value"].clone(), n));
                    Ok(json!({"key": key}))
                }
                "store.get" => Ok(values
                    .get(&(scope, key.clone()))
                    .map_or(Value::Null, |(v, at)| json!({"key": key, "value": v, "updated": at}))),
                "store.list" => {
                    let prefix = args["prefix"].as_str().unwrap_or_default();
                    let mut entries: Vec<_> = values
                        .iter()
                        .filter(|((s, k), _)| *s == scope && k.starts_with(prefix))
                        .map(|((_, k), (v, at))| json!({"key": k, "value": v, "updated": at}))
                        .collect();
                    entries.reverse();
                    Ok(json!({"entries": entries, "cursor": null}))
                }
                other => Err(CallError { code: -32601, message: format!("no {other}") }),
            };
            std::future::ready(answer)
        }
    }

    #[tokio::test]
    async fn the_client_puts_gets_and_lists_with_the_calls_wheeld_reads() {
        let fake = Fake::default();
        let store = Store::new(&fake);
        let pane = Scope::Pane("p3".into());
        store.put(&pane, "post/1", &json!({"title": "one"})).await.unwrap();
        store
            .put_with(&pane, "post/2", &json!("two"), Put { secret: true, delete_after_secs: Some(60) })
            .await
            .unwrap();
        store.put(&Scope::Plugin, "post/9", &json!("elsewhere")).await.unwrap();
        let got = store.get(&pane, "post/1").await.unwrap().unwrap();
        assert_eq!((got.key.as_str(), got.value), ("post/1", json!({"title": "one"})));
        assert_eq!(store.get(&pane, "nothing").await.unwrap(), None);
        let page = store.list(&pane, "post/", Some(10), None).await.unwrap();
        let keys: Vec<_> = page.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["post/2", "post/1"]);
        assert_eq!(page.cursor, None);
        let calls = fake.calls.lock().unwrap();
        assert_eq!(
            calls[1],
            (
                "store.put".to_string(),
                json!({"scope": "pane", "scope_id": "p3", "key": "post/2", "value": "two", "secret": true, "delete_after": 60})
            )
        );
        assert_eq!(calls[2].1, json!({"scope": "plugin", "key": "post/9", "value": "elsewhere", "secret": false, "delete_after": null}));
    }
}
