//! A plugin pane's side of the store (ADR-0071): the `wheel.store` feed and the
//! `wheel.store.put` and `wheel.store.delete` actions, and the deletes that follow a closed pane, a
//! deleted space and a removed plugin. The plugin and the scope's id come from the calling pane,
//! never from what it sends.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use serde_json::{json, Value};
use tokio::sync::broadcast;
use wheel_proto::StoreScope;

use crate::backends::{Hub, PaneCtx, Subscription, Update};
use crate::server::{AppState, Listener};
use crate::spaces::SpaceDir;
use crate::store::{withhold_secret, Slot, Store};

/// The feed's name under `wheel.`.
pub(crate) const FEED: &str = "store";
/// The actions' names under `wheel.`.
pub(crate) const ACTIONS: [&str; 2] = ["store.put", "store.delete"];
/// The `wheel/call` methods a backend whose `[backend] needs` names `store` may call.
pub(crate) const BACKEND_CALLS: [&str; 6] =
    ["store.put", "store.get", "store.list", "store.delete", "store.file", "store.files"];

/// Where a client reads a file attached to a value, with range requests.
pub(crate) const FILE_ROUTE: &str = "/store/file";

/// The scope a call names (`pane` when it names none).
fn scope_of(args: &Value) -> Result<StoreScope, String> {
    match args.get("scope") {
        None | Some(Value::Null) => Ok(StoreScope::Pane),
        Some(s) => serde_json::from_value(s.clone())
            .map_err(|_| format!("scope {s} is not pane, space, folder or plugin")),
    }
}

/// The slot a pane names with `scope`: the id of the pane whose content it shows (a mirror's
/// source), its space's, its space's folder, or its plugin.
fn slot_of(ctx: &PaneCtx, scope: StoreScope) -> Result<Slot, String> {
    let id = match scope {
        StoreScope::Pane => Some(ctx.shown.as_str()),
        StoreScope::Space => Some(ctx.space.as_str()),
        StoreScope::Folder => Some(ctx.cwd.as_str()),
        StoreScope::Plugin => None,
    };
    Slot::new(&ctx.plugin, scope, id)
}

/// The text field `name` of `args`, if any.
fn text<'a>(args: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(v) => Err(format!("{name} {v} is not a string")),
    }
}

/// A refusal of a grant, named by plugin, scope and key as the store names its own.
pub(crate) fn refusal(ctx: Option<&PaneCtx>, args: &Value, why: String) -> String {
    let key = text(args, "key").ok().flatten().or(text(args, "prefix").ok().flatten()).unwrap_or("");
    match ctx.zip(scope_of(args).ok()).and_then(|(ctx, scope)| slot_of(ctx, scope).ok()) {
        Some(slot) => slot.refuse(key, why),
        None => why,
    }
}

/// What a reader's params become in the hub: the slot it reads and what of it, so two panes
/// reading the same key read two cells.
fn cell_params(slot: &Slot, params: &Value) -> Result<Value, String> {
    let key = text(params, "key")?;
    let prefix = text(params, "prefix")?;
    let mut cell = json!({"plugin": slot.plugin, "scope": slot.scope, "scope_id": slot.scope_id});
    match (key, prefix) {
        (Some(_), Some(_)) => return Err(slot.refuse(key.unwrap(), "a read names a key or a prefix, not both")),
        (Some(key), None) => cell["key"] = json!(key),
        (None, prefix) => {
            cell["prefix"] = json!(prefix.unwrap_or(""));
            if let Some(limit) = params.get("limit").filter(|v| !v.is_null()) {
                let limit = limit.as_u64().ok_or_else(|| slot.refuse("", format!("limit {limit} is not a count")))?;
                cell["limit"] = json!(limit);
            }
            if let Some(cursor) = text(params, "cursor")? {
                cell["cursor"] = json!(cursor);
            }
        }
    }
    Ok(cell)
}

/// The slot a cell's params name.
fn cell_slot(cell: &Value) -> Option<Slot> {
    Some(Slot {
        plugin: cell.get("plugin")?.as_str()?.to_string(),
        scope: serde_json::from_value(cell.get("scope")?.clone()).ok()?,
        scope_id: cell.get("scope_id")?.as_str()?.to_string(),
    })
}

/// The feed's value for a cell: the entry under its key (null when none), or a page of entries
/// under its prefix with the cursor of the next page. A secret value is withheld.
fn cell_value(store: &Store, slot: &Slot, cell: &Value) -> Result<Value, String> {
    if let Some(key) = cell.get("key").and_then(Value::as_str) {
        let entry = store.get(slot, key)?.map(withhold_secret);
        return Ok(json!(entry));
    }
    let prefix = cell.get("prefix").and_then(Value::as_str).unwrap_or("");
    let limit = cell.get("limit").and_then(Value::as_u64).map(|l| l.min(u32::MAX as u64) as u32);
    let cursor = cell.get("cursor").and_then(Value::as_str);
    let (entries, next) = store.list(slot, prefix, limit, cursor)?;
    let entries: Vec<_> = entries.into_iter().map(withhold_secret).collect();
    Ok(json!({"entries": entries, "cursor": next}))
}

/// Send every reader of `slot` its value now. Runs on the store's thread after a write, so a
/// reader's value is never older than the last write queued before it.
pub(crate) fn refresh(hub: &Hub, store: &Store, slot: &Slot) {
    hub.publish_where(FEED, |cell| {
        if cell_slot(cell).as_ref() != Some(slot) {
            return None;
        }
        match cell_value(store, slot, cell) {
            Ok(value) => Some(value),
            Err(e) => {
                tracing::warn!(error = %e, "store feed not refreshed");
                None
            }
        }
    });
}

/// The path a client reads an attached file at (with the token as a bearer header).
fn file_url(slot: &Slot, key: &str, name: &str) -> String {
    let q = |v: &str| wheel_proto::hosts::query_value(v);
    format!(
        "{FILE_ROUTE}?plugin={}&scope={}&scope_id={}&key={}&name={}",
        q(&slot.plugin),
        slot.scope.as_str(),
        q(&slot.scope_id),
        q(key),
        q(name)
    )
}

/// The route that serves attached files.
pub(crate) fn router(state: Arc<AppState>) -> Router {
    Router::new().route(FILE_ROUTE, get(get_file)).with_state(state)
}

/// Serve a file attached to a value, with range requests. A secret value's files reach no client.
async fn get_file(
    State(state): State<Arc<AppState>>,
    axum::Extension(listener): axum::Extension<Listener>,
    Query(query): Query<HashMap<String, String>>,
    req: axum::extract::Request,
) -> Response {
    let headers = req.headers().clone();
    if let Err(status) = state.admit("store file", &headers, crate::uploads::bearer(&headers), listener) {
        return status.into_response();
    }
    let arg = |name: &str| query.get(name).cloned().unwrap_or_default();
    let scope = match serde_json::from_value::<StoreScope>(Value::String(arg("scope"))) {
        Ok(scope) => scope,
        Err(_) => return (StatusCode::BAD_REQUEST, "scope is pane, space, folder or plugin").into_response(),
    };
    let slot = match Slot::new(&arg("plugin"), scope, Some(arg("scope_id")).filter(|s| !s.is_empty()).as_deref()) {
        Ok(slot) => slot,
        Err(why) => return (StatusCode::BAD_REQUEST, why).into_response(),
    };
    let (key, name) = (arg("key"), arg("name"));
    let found = {
        let (slot, key, name) = (slot.clone(), key.clone(), name.clone());
        state.store_call(move |store| store.attached(&slot, &key, &name)).await
    };
    match found {
        Ok(Some((path, false))) => crate::web::serve_file("store file", &path, &headers, req).await,
        Ok(Some((_, true))) => (StatusCode::FORBIDDEN, slot.refuse(&key, "a secret value's files reach no client")).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, slot.refuse(&key, format!("no file {name:?} is attached"))).into_response(),
        Err(why) => (StatusCode::SERVICE_UNAVAILABLE, why).into_response(),
    }
}

type Read = (Subscription, Option<Value>, bool, broadcast::Receiver<Update>);

impl AppState {
    /// Run `op` on the store's thread and return what it returned.
    pub(crate) async fn store_call<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Store) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let queue = self.store.as_ref().map_err(|why| format!("plugin storage is unavailable: {why}"))?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        queue.run(Box::new(move |store| {
            let _ = tx.send(op(store));
        }))?;
        rx.await.map_err(|_| "plugin storage stopped before it answered".to_string())?
    }

    /// Read `wheel.store` for plugin pane `pane`, whose grant the caller checked. The value is
    /// read and the reader joins the hub in one job on the store's thread, so no write falls
    /// between them.
    pub(crate) async fn store_feed_subscribe(&self, ctx: &PaneCtx, params: &Value) -> Result<Read, String> {
        let slot = slot_of(ctx, scope_of(params).map_err(|e| refusal(Some(ctx), &Value::Null, e))?)?;
        let cell = cell_params(&slot, params)?;
        let hub = self.backends.hub.clone();
        self.store_call(move |store| {
            let value = cell_value(store, &slot, &cell)?;
            Ok(hub.subscribe("wheel", FEED, &cell, Some(value)))
        })
        .await
    }

    /// Run `wheel.store.put {scope, key, value, secret, delete_after}` or `wheel.store.delete
    /// {scope, key}` for plugin pane `pane`, whose grant the caller checked.
    pub(crate) async fn store_action(&self, ctx: &PaneCtx, pane: &str, name: &str, args: Value) -> Result<Value, String> {
        let scope = scope_of(&args).map_err(|e| refusal(Some(ctx), &Value::Null, e))?;
        let slot = slot_of(ctx, scope)?;
        let key = text(&args, "key")
            .map_err(|e| slot.refuse("", e))?
            .ok_or_else(|| slot.refuse("", format!("wheel.{name} takes args {{scope, key, ...}}; key is missing")))?
            .to_string();
        let hub = self.backends.hub.clone();
        if name == "store.delete" {
            return self
                .store_call(move |store| {
                    let deleted = store.delete(&slot, &key)?;
                    refresh(&hub, store, &slot);
                    Ok(json!({"key": key, "deleted": deleted}))
                })
                .await;
        }
        let value = args.get("value").cloned().ok_or_else(|| slot.refuse(&key, "wheel.store.put takes a value"))?;
        let secret = args.get("secret").and_then(Value::as_bool).unwrap_or(false);
        let delete_after = match args.get("delete_after").filter(|v| !v.is_null()) {
            None => None,
            Some(v) => Some(v.as_u64().ok_or_else(|| slot.refuse(&key, format!("delete_after {v} is not seconds")))?),
        };
        tracing::info!(%pane, plugin = %slot.plugin, scope = slot.scope.as_str(), key = %key, secret, "store put from a pane");
        self.store_call(move |store| {
            store.put(&slot, &key, &value, secret, delete_after)?;
            refresh(&hub, store, &slot);
            Ok(json!({"key": key}))
        })
        .await
    }

    /// Run a backend's `wheel/call` store method for `plugin`, the backend's own: `store.put {scope,
    /// scope_id, key, value, secret, delete_after}`, `store.get {scope, scope_id, key}`, `store.list
    /// {scope, scope_id, prefix, limit, cursor}`, `store.delete {scope, scope_id, key}`, `store.file
    /// {scope, scope_id, key, name}` (attaches a file and returns where it lives) and `store.files
    /// {scope, scope_id, key}`. A backend reads its own secret values.
    pub(crate) async fn backend_store_call(&self, plugin: &str, method: &str, args: Value) -> Result<Value, String> {
        let scope: StoreScope = match args.get("scope") {
            Some(s) => serde_json::from_value(s.clone())
                .map_err(|_| format!("{method}: scope {s} is not pane, space, folder or plugin"))?,
            None => return Err(format!("{method}: takes a scope (pane, space, folder or plugin)")),
        };
        let slot = Slot::new(plugin, scope, text(&args, "scope_id").map_err(|e| format!("{method}: {e}"))?)?;
        let field = |name: &str| -> Result<String, String> {
            text(&args, name)
                .map_err(|e| slot.refuse("", e))?
                .map(str::to_string)
                .ok_or_else(|| slot.refuse("", format!("{method} takes a {name}")))
        };
        let hub = self.backends.hub.clone();
        match method {
            "store.put" => {
                let key = field("key")?;
                let value = args.get("value").cloned().ok_or_else(|| slot.refuse(&key, "store.put takes a value"))?;
                let secret = args.get("secret").and_then(Value::as_bool).unwrap_or(false);
                let delete_after = match args.get("delete_after").filter(|v| !v.is_null()) {
                    None => None,
                    Some(v) => Some(v.as_u64().ok_or_else(|| slot.refuse(&key, format!("delete_after {v} is not seconds")))?),
                };
                self.store_call(move |store| {
                    store.put(&slot, &key, &value, secret, delete_after)?;
                    refresh(&hub, store, &slot);
                    Ok(json!({"key": key}))
                })
                .await
            }
            "store.get" => {
                let key = field("key")?;
                self.store_call(move |store| Ok(json!(store.get(&slot, &key)?))).await
            }
            "store.list" => {
                let prefix = text(&args, "prefix").map_err(|e| slot.refuse("", e))?.unwrap_or("").to_string();
                let limit = args.get("limit").and_then(Value::as_u64).map(|l| l.min(u32::MAX as u64) as u32);
                let cursor = text(&args, "cursor").map_err(|e| slot.refuse(&prefix, e))?.map(str::to_string);
                self.store_call(move |store| {
                    let (entries, next) = store.list(&slot, &prefix, limit, cursor.as_deref())?;
                    Ok(json!({"entries": entries, "cursor": next}))
                })
                .await
            }
            "store.delete" => {
                let key = field("key")?;
                self.store_call(move |store| {
                    let deleted = store.delete(&slot, &key)?;
                    refresh(&hub, store, &slot);
                    Ok(json!({"key": key, "deleted": deleted}))
                })
                .await
            }
            "store.file" => {
                let (key, name) = (field("key")?, field("name")?);
                let url = file_url(&slot, &key, &name);
                self.store_call(move |store| {
                    let path = store.attach_file(&slot, &key, &name)?;
                    tracing::info!(plugin = %slot.plugin, scope = slot.scope.as_str(), key = %key, %name, "store file attached");
                    Ok(json!({"name": name, "path": path, "url": url}))
                })
                .await
            }
            _ => {
                let key = field("key")?;
                self.store_call(move |store| {
                    let files: Vec<_> = store
                        .files_of(&slot, &key)?
                        .into_iter()
                        .map(|(name, bytes)| json!({"name": name, "bytes": bytes, "url": file_url(&slot, &key, &name)}))
                        .collect();
                    Ok(json!({"files": files}))
                })
                .await
            }
        }
    }

    /// Delete every plugin's values in each scope of `gone` (closed panes, a deleted space), on the
    /// store's thread; the caller may hold the spaces lock.
    pub(crate) fn store_forget(&self, gone: Vec<(StoreScope, String)>) {
        let Ok(queue) = &self.store else { return };
        let queued = queue.run(Box::new(move |store| {
            for (scope, id) in gone {
                match store.forget_scope(scope, &id) {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(scope = scope.as_str(), id = %id, deleted = n, "store values of a closed scope deleted"),
                    Err(e) => tracing::warn!(error = %e, "store values of a closed scope not deleted"),
                }
            }
        }));
        if let Err(why) = queued {
            tracing::warn!(%why, "store values of a closed scope not deleted");
        }
    }

    /// Whether a live `wheel.store` read of `pane` with `params` now names another slot than the
    /// one its subscription reads (`cell`): the pane moved to another space, or shows another plugin.
    pub(crate) fn store_slot_moved(&self, pane: &str, feed: &str, params: &Value, cell: &Value) -> bool {
        if feed.strip_prefix("wheel.") != Some(FEED) {
            return false;
        }
        let now = self.plugin_pane_ctx(pane).ok().and_then(|ctx| slot_of(&ctx, scope_of(params).ok()?).ok());
        now.is_some() && now != cell_slot(cell)
    }

    /// Take a census of the plugin packages in folders on disk, by id, from the machine's plugin
    /// folder and every open space's. Without `forget` the census only grows, so a layout change
    /// between a folder's removal and the watch's read of it hides nothing. With `forget`, each id
    /// the last census found in a folder now gone from disk has its values checked
    /// ([`AppState::forget_unresolved`]), and the census becomes what is on disk now.
    pub(crate) fn plugin_census(&self, forget: bool) {
        let machine = self.machine_plugins();
        let dirs: Vec<String> = self.spaces.lock().unwrap().spaces.iter().map(|s| s.dir()).collect();
        let mut now: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut found = |packages: Vec<crate::plugins::Package>| {
            for package in packages {
                let key = package.key();
                if !key.starts_with("builtin:") {
                    now.entry(package.info.id.clone()).or_default().insert(key);
                }
            }
        };
        found(crate::plugins::discover(None, &machine));
        for dir in &dirs {
            found(crate::plugins::discover(Some(dir), &machine));
        }
        let mut census = self.plugin_census.lock().unwrap();
        if !forget {
            for (id, folders) in now {
                census.entry(id).or_default().extend(folders);
            }
            return;
        }
        let before = std::mem::replace(&mut *census, now.clone());
        drop(census);
        let lost: Vec<String> = before
            .into_iter()
            .filter(|(_, folders)| folders.iter().any(|f| !Path::new(f).exists()))
            .map(|(id, _)| id)
            .collect();
        if !lost.is_empty() {
            self.forget_unresolved(&lost, &now);
        }
    }

    /// Delete the values of each plugin in `lost` (one of its package folders is gone) that its
    /// scope can no longer reach: a folder's (one that exists) whose project has no package of
    /// that id, an open space's whose project has none, a pane's in such a space. A plugin's own
    /// values go only when no package of its id is left in any folder the census or its stored
    /// folders name. A project with no open space keeps its values while its own copy remains.
    fn forget_unresolved(&self, lost: &[String], now: &BTreeMap<String, BTreeSet<String>>) {
        let Ok(queue) = &self.store else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        let lost_ids = lost.to_vec();
        let asked = queue.run(Box::new(move |store| {
            let _ = tx.send(lost_ids.iter().map(|p| store.slots_of(p)).collect::<Result<Vec<_>, _>>());
        }));
        let slots = match asked.and_then(|()| rx.recv().map_err(|e| e.to_string())) {
            Ok(Ok(slots)) => slots.into_iter().flatten().collect::<Vec<Slot>>(),
            Ok(Err(e)) | Err(e) => {
                tracing::warn!(error = %e, "a removed plugin's store values were not checked");
                return;
            }
        };
        let machine = self.machine_plugins();
        let mut ids_at: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut resolves = |project: &str, plugin: &str| {
            ids_at
                .entry(project.to_string())
                .or_insert_with(|| crate::plugins::discover(Some(project), &machine).into_iter().map(|p| p.info.id).collect())
                .contains(plugin)
        };
        // Where each open space and pane is: its project.
        let (space_dirs, pane_dirs) = {
            let spaces = self.spaces.lock().unwrap();
            let space_dirs: BTreeMap<String, String> = spaces.spaces.iter().map(|s| (s.id.clone(), s.dir())).collect();
            let pane_dirs: BTreeMap<String, String> = spaces
                .spaces
                .iter()
                .flat_map(|s| crate::spaces::space_panes(s).into_iter().map(move |(p, _)| (p.to_string(), s.pane_project(p))))
                .collect();
            (space_dirs, pane_dirs)
        };
        let mut doomed = Vec::new();
        let mut kept_folder = BTreeSet::new();
        for slot in &slots {
            let unreachable = match slot.scope {
                StoreScope::Folder => {
                    let project = crate::spaces::project_root(&slot.scope_id);
                    let reaches = !Path::new(&slot.scope_id).is_dir() || resolves(&project, &slot.plugin);
                    if reaches {
                        kept_folder.insert(slot.plugin.clone());
                    }
                    !reaches
                }
                StoreScope::Space => space_dirs.get(&slot.scope_id).is_some_and(|d| !resolves(d, &slot.plugin)),
                StoreScope::Pane => {
                    let project = wheel_proto::parse_view_address(&slot.scope_id)
                        .and_then(|(space, _, _)| space_dirs.get(space))
                        .or_else(|| pane_dirs.get(&slot.scope_id));
                    project.is_some_and(|d| !resolves(d, &slot.plugin))
                }
                StoreScope::Plugin => false,
            };
            if unreachable {
                doomed.push(slot.clone());
            }
        }
        for slot in slots.iter().filter(|s| s.scope == StoreScope::Plugin) {
            if !now.contains_key(&slot.plugin) && !kept_folder.contains(&slot.plugin) {
                doomed.push(slot.clone());
            }
        }
        if doomed.is_empty() {
            return;
        }
        let queued = queue.run(Box::new(move |store| {
            for slot in doomed {
                match store.forget_slot(&slot) {
                    Ok(n) => tracing::info!(plugin = %slot.plugin, scope = slot.scope.as_str(), id = %slot.scope_id, deleted = n, "plugin removed; its store values there deleted"),
                    Err(e) => tracing::warn!(error = %e, "a removed plugin's store values were not deleted"),
                }
            }
        }));
        if let Err(why) = queued {
            tracing::warn!(%why, "a removed plugin's store values were not deleted");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_proto::{NewPaneKind, Node, PluginPaneRef};

    fn package(space: &Path, id: &str, reads: &str, actions: &str) {
        let dir = space.join(".wheel/plugins").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.luau"), "return {}").unwrap();
        std::fs::write(
            dir.join("wheel-plugin.toml"),
            format!(
                "[plugin]\nid = \"{id}\"\nversion = \"0.1.0\"\n\n[[pane]]\nid = \"main\"\ntitle = \"{id}\"\nscript = \"main.luau\"\nreads = {reads}\nactions = {actions}\n"
            ),
        )
        .unwrap();
    }

    async fn show(state: &Arc<AppState>, pane: &str, plugin: &str) {
        let shows = PluginPaneRef { plugin: plugin.into(), pane: "main".into() };
        state.pane_set_kind(pane, NewPaneKind::Plugin, None, None, None, Some(shows)).await.unwrap();
    }

    async fn rows(state: &Arc<AppState>, plugin: &str) -> Vec<(StoreScope, String, u64)> {
        let plugin = plugin.to_string();
        let rows = state.store_call(move |s| s.usage(Some(&plugin))).await.unwrap();
        rows.into_iter().map(|r| (r.scope, r.scope_id, r.values)).collect()
    }

    async fn next_value(rx: &mut broadcast::Receiver<Update>) -> Value {
        match tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.unwrap().unwrap() {
            Update::Value(v) => v,
            other => panic!("not a value: {other:?}"),
        }
    }

    /// Cases 1, 2, 3, 4, 5, 6 and 7 of wheel-63mel against a real state and plugin folder.
    #[tokio::test]
    async fn a_pane_saves_and_reads_its_values_and_they_go_with_the_pane_space_and_plugin() {
        let base = crate::test_support::scratch();
        let dir = base.join("space");
        package(&dir, "counter", r#"["wheel.store"]"#, r#"["wheel.store.*"]"#);
        package(&dir, "other", r#"["wheel.store"]"#, r#"["wheel.store.*"]"#);
        package(&dir, "blind", "[]", "[]");
        let state = AppState::new("/dev/null".into(), "t".into(), base.join("inst"), "/bin/false".into());
        let space = state.space_create(Some(dir.to_str().unwrap().into()), None, true, None, None).unwrap();
        let Node::Pane { id: counter, .. } = space.root else { panic!("a new space is one pane") };
        let (other, _) = state.pane_split(&counter, None, None).unwrap();
        let (blind, _) = state.pane_split(&counter, None, None).unwrap();
        show(&state, &counter, "counter").await;
        show(&state, &other, "other").await;
        show(&state, &blind, "blind").await;
        state.plugin_census(false);

        // 1: a put reaches the reader, and a later read returns it.
        let key = json!({"key": "count"});
        let (_sub, value, _, mut rx) = state.feed_subscribe(&counter, "wheel.store", &key).await.unwrap();
        assert_eq!(value, Some(Value::Null), "nothing stored yet");
        state.plugin_action(&counter, "wheel.store.put", json!({"key": "count", "value": 7})).await.unwrap();
        assert_eq!(next_value(&mut rx).await["value"], json!(7));
        let (_again, value, _, _) = state.feed_subscribe(&counter, "wheel.store", &key).await.unwrap();
        assert_eq!(value.unwrap()["value"], json!(7));

        // 6: a secret value never reaches the pane.
        state
            .plugin_action(&counter, "wheel.store.put", json!({"key": "token", "value": "s3cret", "secret": true}))
            .await
            .unwrap();
        let (_s, value, _, _) = state.feed_subscribe(&counter, "wheel.store", &json!({"key": "token"})).await.unwrap();
        let entry = value.unwrap();
        assert_eq!((entry["value"].clone(), entry["secret"].clone()), (Value::Null, json!(true)));
        let (_l, page, _, _) = state.feed_subscribe(&counter, "wheel.store", &json!({"prefix": ""})).await.unwrap();
        assert!(!page.unwrap().to_string().contains("s3cret"), "nor through a prefix read");

        // 7: another plugin reading the same space key reads its own, empty slot.
        state
            .plugin_action(&counter, "wheel.store.put", json!({"scope": "space", "key": "shared", "value": 1}))
            .await
            .unwrap();
        let (_o, value, _, _) =
            state.feed_subscribe(&other, "wheel.store", &json!({"scope": "space", "key": "shared"})).await.unwrap();
        assert_eq!(value, Some(Value::Null));

        // 5: a pane whose reads and actions omit the store is refused, naming plugin, scope and key.
        let Err(why) = state.feed_subscribe(&blind, "wheel.store", &key).await else { panic!("blind may not read") };
        assert!(why.starts_with(&format!("plugin \"blind\", scope pane \"{blind}\", key \"count\": ")), "{why}");
        let why = state.plugin_action(&blind, "wheel.store.put", json!({"key": "count", "value": 1})).await.unwrap_err();
        assert!(why.starts_with(&format!("plugin \"blind\", scope pane \"{blind}\", key \"count\": ")), "{why}");

        // wheeld's own actions and feeds are listed when a pane names one it lacks.
        let why = state.plugin_action(&counter, "wheel.nope", json!({})).await.unwrap_err();
        assert!(why.ends_with("wheel.agent.send, wheel.agent.answer, wheel.usage.refresh, wheel.store.put, wheel.store.delete"), "{why}");

        // A mirror of the counter reads and writes the counter's own pane values.
        let mirror = state.pane_mirror(&counter, &space.id).unwrap();
        let (_m, value, _, _) = state.feed_subscribe(&mirror, "wheel.store", &key).await.unwrap();
        assert_eq!(value.unwrap()["value"], json!(7), "a mirror shows its source's value");

        // A live read follows its pane: showing another plugin, the same params name another slot.
        let cell = _again.params().clone();
        assert!(!state.store_slot_moved(&counter, "wheel.store", &key, &cell));
        show(&state, &counter, "other").await;
        assert!(state.store_slot_moved(&counter, "wheel.store", &key, &cell));
        show(&state, &counter, "counter").await;

        // 2: closing the pane deletes its values.
        state.pane_close(&counter).unwrap();
        assert_eq!(rows(&state, "counter").await, vec![(StoreScope::Space, space.id.clone(), 1)]);

        // 4: removing a plugin's folder deletes its values; a plugin whose folder stays keeps them.
        state
            .plugin_action(&other, "wheel.store.put", json!({"scope": "plugin", "key": "k", "value": 2}))
            .await
            .unwrap();
        std::fs::remove_dir_all(dir.join(".wheel/plugins/other")).unwrap();
        // A layout change before the watch reads the removal hides nothing.
        state.plugin_census(false);
        state.plugin_census(true);
        assert_eq!(rows(&state, "other").await, vec![]);
        assert_eq!(rows(&state, "counter").await.len(), 1);

        // 3: deleting the space deletes its values.
        state.space_close(&space.id, false).unwrap();
        assert_eq!(rows(&state, "counter").await, vec![]);
    }

    /// Removing a plugin from one project keeps its values in another project that has its own
    /// copy and no open space, folder and plugin values alike.
    #[tokio::test]
    async fn removing_a_plugin_from_one_project_keeps_another_projects_values() {
        let base = crate::test_support::scratch();
        let (one, two) = (base.join("one"), base.join("two"));
        package(&one, "counter", r#"["wheel.store"]"#, r#"["wheel.store.*"]"#);
        package(&two, "counter", r#"["wheel.store"]"#, r#"["wheel.store.*"]"#);
        std::fs::write(two.join("wheel.toml"), "").unwrap();
        let state = AppState::new("/dev/null".into(), "t".into(), base.join("inst"), "/bin/false".into());
        let two_id = two.to_str().unwrap().to_string();
        let slot = Slot::new("counter", StoreScope::Folder, Some(&two_id)).unwrap();
        let plugin = Slot::new("counter", StoreScope::Plugin, None).unwrap();
        state
            .store_call(move |s| {
                s.put(&slot, "k", &json!(1), false, None)?;
                s.put(&plugin, "k", &json!(2), false, None)
            })
            .await
            .unwrap();
        let space = state.space_create(Some(one.to_str().unwrap().into()), None, true, None, None).unwrap();
        let Node::Pane { id: pane, .. } = space.root else { panic!("a new space is one pane") };
        show(&state, &pane, "counter").await;
        state.plugin_action(&pane, "wheel.store.put", json!({"scope": "space", "key": "s", "value": 3})).await.unwrap();
        state.plugin_census(false);
        std::fs::remove_dir_all(one.join(".wheel/plugins/counter")).unwrap();
        state.plugin_census(true);
        let mut left = rows(&state, "counter").await;
        left.sort_by_key(|(scope, id, _)| (scope.as_str(), id.clone()));
        assert_eq!(left, vec![(StoreScope::Folder, two_id, 1), (StoreScope::Plugin, "counter".into(), 1)]);
    }

    /// A backend's store calls: two backends of one plugin share values, a backend reads its own
    /// secret, an attached file grows and goes with its value.
    #[tokio::test]
    async fn a_backend_saves_values_and_files_and_reads_its_secrets() {
        use std::io::Write;
        let base = crate::test_support::scratch();
        let state = AppState::new("/dev/null".into(), "t".into(), base.join("inst"), "/bin/false".into());
        let call = |method: &'static str, args: Value| {
            let state = state.clone();
            async move { state.backend_store_call("feed", method, args).await }
        };
        let at = json!({"scope": "plugin"});
        let with = |extra: Value| {
            let mut args = at.clone();
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            args
        };
        call("store.put", with(json!({"key": "a", "value": 1}))).await.unwrap();
        state.backend_store_call("feed", "store.put", with(json!({"key": "b", "value": 2}))).await.unwrap();
        let listed = call("store.list", at.clone()).await.unwrap();
        let keys: Vec<_> = listed["entries"].as_array().unwrap().iter().map(|e| e["key"].clone()).collect();
        assert_eq!(keys.len(), 2, "both writers' keys are listed: {listed}");

        call("store.put", with(json!({"key": "token", "value": "s3cret", "secret": true}))).await.unwrap();
        assert_eq!(call("store.get", with(json!({"key": "token"}))).await.unwrap()["value"], json!("s3cret"));
        let other = state.backend_store_call("other", "store.get", with(json!({"key": "token"}))).await.unwrap();
        assert_eq!(other, Value::Null, "another plugin reads its own, empty slot");

        let file = call("store.file", with(json!({"key": "a", "name": "log.txt"}))).await.unwrap();
        let path = std::path::PathBuf::from(file["path"].as_str().unwrap());
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"0123456789").unwrap();
        assert!(file["url"].as_str().unwrap().starts_with("/store/file?plugin=feed&scope=plugin"), "{file}");
        let files = call("store.files", with(json!({"key": "a"}))).await.unwrap();
        assert_eq!(files["files"][0]["bytes"], json!(10));
        let before = rows(&state, "feed").await;
        call("store.delete", with(json!({"key": "a"}))).await.unwrap();
        assert!(!path.exists(), "deleting the value deletes its file");
        let after = rows(&state, "feed").await;
        assert_eq!((before[0].2, after[0].2), (3, 2));
        let bytes = |rows: Vec<wheel_proto::StoreUsageRow>| rows[0].bytes;
        let usage = state.store_call(|s| s.usage(Some("feed"))).await.unwrap();
        assert_eq!(bytes(usage), 1 + 8, "the file's bytes are gone from usage");

        let why = call("store.get", json!({"key": "a"})).await.unwrap_err();
        assert!(why.contains("takes a scope"), "{why}");
    }
}
