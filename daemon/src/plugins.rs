//! Plugin packages (ADR-0041): a folder holding `wheel-plugin.toml` and the Luau scripts of its
//! panes. wheeld finds the packages a space can use, sends a plugin pane's script source to
//! clients (`plugin_source`) with every other `.luau` file of its package for `require`, and
//! watches the package folders so a save reaches every open pane within a moment. It never runs a script: each client does.
//!
//! A package comes from the space's project (`<project>/.wheel/plugins/<id>/`), this machine
//! (`plugins/<id>/` beside the machine `wheel.toml`) or is compiled into wheeld. An id resolves to
//! the first package carrying it, in that order.
use crate::spaces::SpaceDir;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use notify::{EventKind, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use wheel_proto::{
    AgentActionHelp, BackendInfo, BackendState, BackendTransport, PluginHelp, PluginInfo, PluginLinkInfo, PluginPaneInfo, PluginScope, PluginViewInfo,
    ServerMsg, ViewInfo,
};

use crate::plugin_interest::{Changed, Interest};
use crate::server::AppState;
use crate::spaces::{space_panes, Spaces};
use wheel_proto::PaneKind;

/// The manifest's file name.
pub(crate) const MANIFEST: &str = "wheel-plugin.toml";

/// A built-in package: its id and its files, as (path in the package, text).
type Builtin = (&'static str, &'static [(&'static str, &'static str)]);

/// The packages compiled into wheeld. Adding one is one line here.
const BUILTINS: &[Builtin] = &[
    (
        "sample",
        &[
            (
                MANIFEST,
                include_str!("../plugins/sample/wheel-plugin.toml"),
            ),
            ("main.luau", include_str!("../plugins/sample/main.luau")),
        ],
    ),
];

/// The plugin and plugin pane a pane of `kind` shows: a plugin pane's own, none for any other
/// kind. Every place that reads a pane's script, feeds or actions asks this.
pub(crate) fn shown_plugin(kind: &PaneKind) -> Option<(String, String)> {
    match kind {
        PaneKind::Plugin { plugin, pane, .. } => Some((plugin.clone(), pane.clone())),
        _ => None,
    }
}

/// Where a package's files are.
#[derive(Debug, Clone)]
enum Files {
    Dir(PathBuf),
    Builtin(&'static [(&'static str, &'static str)]),
}

/// A package found on disk (or compiled in), its manifest read.
#[derive(Debug, Clone)]
pub(crate) struct Package {
    pub info: PluginInfo,
    files: Files,
}

impl Package {
    /// Whether the package runs a process of its own that serves its pages.
    fn hosts_pages(&self) -> bool {
        self.info.backend.as_ref().is_some_and(|b| b.command != wheel_plugin_sdk::commands::BACKEND_COMMAND)
    }

    /// What one backend instance is keyed by: the package folder, or `builtin:<id>` for a package
    /// compiled in.
    pub(crate) fn key(&self) -> String {
        match &self.files {
            Files::Dir(dir) => dir.display().to_string(),
            Files::Builtin(_) => format!("builtin:{}", self.info.id),
        }
    }

    /// The folder a backend runs in, None for a package compiled in.
    pub(crate) fn dir(&self) -> Option<&Path> {
        match &self.files {
            Files::Dir(dir) => Some(dir),
            Files::Builtin(_) => None,
        }
    }
}

#[derive(serde::Deserialize)]
struct RawManifest {
    plugin: RawPlugin,
    #[serde(default)]
    pane: Vec<RawPane>,
    #[serde(default)]
    view: Vec<RawView>,
    #[serde(default)]
    link: Vec<RawLink>,
    backend: Option<RawBackend>,
    agent: Option<RawAgent>,
    /// Read again by `wheel_plugin_sdk::commands`, which owns the table's shape.
    commands: Option<toml::Value>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLink {
    id: String,
    #[serde(rename = "match")]
    patterns: Vec<String>,
    action: String,
}

/// A manifest's `[[link]]` entries, checked: plain unique ids, at least one pattern, and one
/// action name of the package's own backend.
fn parse_links(raw: Vec<RawLink>, backend: bool) -> Result<Vec<PluginLinkInfo>, String> {
    if !raw.is_empty() && !backend {
        return Err(format!("{MANIFEST}: [[link]] needs a [backend] or a [commands] table"));
    }
    let mut seen = BTreeSet::new();
    raw.into_iter()
        .map(|link| {
            if !plain_name(&link.id) || !seen.insert(link.id.clone()) {
                return Err(format!("{MANIFEST}: link id {:?} is not one plain name used once", link.id));
            }
            if link.patterns.is_empty() || link.patterns.iter().any(String::is_empty) {
                return Err(format!("{MANIFEST}: link {:?} needs a match list of patterns", link.id));
            }
            if link.action.is_empty() || link.action.contains('.') {
                return Err(format!("{MANIFEST}: link {:?} action {:?} is not one action name", link.id, link.action));
            }
            Ok(PluginLinkInfo { id: link.id, patterns: link.patterns, action: link.action })
        })
        .collect()
}

/// `[agent]`: the actions of this plugin an agent pane may invoke (ADR-0045).
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgent {
    #[serde(default)]
    actions: Vec<String>,
}

#[derive(serde::Deserialize)]
struct RawBackend {
    command: String,
    connect: Option<String>,
    transport: Option<String>,
    restart: Option<String>,
    #[serde(default)]
    watch: Vec<String>,
    #[serde(default)]
    needs: Vec<String>,
}

/// What a manifest says: the package's id, version, panes, views and `[backend]`.
#[derive(Debug)]
pub(crate) struct Manifest {
    pub id: String,
    pub version: String,
    pub icon: Option<String>,
    pub panes: Vec<PluginPaneInfo>,
    pub views: Vec<PluginViewInfo>,
    pub backend: Option<BackendInfo>,
    pub links: Vec<PluginLinkInfo>,
    /// `[agent] actions`: the actions, by their own names, any agent may invoke (an agent pane, or a terminal pane an agent runs in).
    pub agent_actions: Vec<String>,
}

#[derive(serde::Deserialize)]
struct RawPlugin {
    id: String,
    version: String,
    icon: Option<String>,
}

#[derive(serde::Deserialize)]
struct RawPane {
    id: String,
    title: String,
    script: Option<String>,
    page: Option<String>,
    items: Option<String>,
    #[serde(default)]
    watch: Vec<String>,
    #[serde(default)]
    reads: Vec<String>,
    #[serde(default)]
    actions: Vec<String>,
    description: Option<String>,
}

#[derive(serde::Deserialize)]
struct RawView {
    id: String,
    title: String,
    icon: String,
    script: String,
    #[serde(default)]
    reads: Vec<String>,
    #[serde(default)]
    actions: Vec<String>,
    badge: Option<String>,
}

/// A manifest's `[[view]]` entries, checked: plain unique ids, a title and an icon, a script inside
/// the package, and a badge the view's own `reads` match, since a client reads it as the view.
fn parse_views(raw: Vec<RawView>) -> Result<Vec<PluginViewInfo>, String> {
    let mut seen = BTreeSet::new();
    let mut views = Vec::new();
    for view in raw {
        if !plain_name(&view.id) {
            return Err(format!("{MANIFEST}: view id {:?} is not one plain name", view.id));
        }
        if !seen.insert(view.id.clone()) {
            return Err(format!("{MANIFEST}: view id {:?} appears twice", view.id));
        }
        if view.title.trim().is_empty() || view.icon.trim().is_empty() {
            return Err(format!("{MANIFEST}: view {:?} needs a title and an icon", view.id));
        }
        if !inside_package(&view.script) {
            return Err(format!(
                "{MANIFEST}: the script of view {:?}, {:?}, must be a path inside the package folder",
                view.id, view.script
            ));
        }
        if let Some(badge) = &view.badge {
            if !view.reads.iter().any(|r| glob_match(r, badge)) {
                return Err(format!(
                    "{MANIFEST}: the badge of view {:?}, {badge:?}, is not a feed its reads match",
                    view.id
                ));
            }
        }
        views.push(PluginViewInfo {
            id: view.id,
            title: view.title,
            icon: view.icon,
            script: view.script,
            reads: view.reads,
            actions: view.actions,
            badge: view.badge,
        });
    }
    Ok(views)
}

/// Whether `name` is one plain name: no separator, no dot-dot, not empty.
pub(crate) fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

/// Whether `script` stays inside the package folder: relative, with no `..`.
fn inside_package(script: &str) -> bool {
    let path = Path::new(script);
    !script.is_empty()
        && !path.is_absolute()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// A manifest's `[backend]`, its process not started.
fn parse_backend(raw: RawBackend) -> Result<BackendInfo, String> {
    if raw.command.trim().is_empty() {
        return Err(format!("{MANIFEST}: [backend] command is empty"));
    }
    let transport = match raw.transport.as_deref() {
        None | Some("stdio") => BackendTransport::Stdio,
        Some("unix") => BackendTransport::Unix,
        Some(other) => {
            return Err(format!(
                "{MANIFEST}: [backend] transport {other:?} is not \"stdio\" or \"unix\""
            ))
        }
    };
    let restart = match raw.restart.as_deref() {
        None => "on-failure".to_string(),
        Some(r @ ("always" | "on-failure" | "never")) => r.to_string(),
        Some(other) => {
            return Err(format!(
                "{MANIFEST}: [backend] restart {other:?} is not \"always\", \"on-failure\" or \"never\""
            ))
        }
    };
    let attach = match raw.connect.as_deref().map(str::trim) {
        None => None,
        Some(connect) => {
            crate::external_backends::parse_unix_connect(connect)
                .map_err(|why| format!("{MANIFEST}: [backend] {why}"))?;
            Some(connect.to_string())
        }
    };
    Ok(BackendInfo {
        command: raw.command,
        attach,
        transport,
        restart,
        watch: raw.watch,
        needs: raw.needs,
        state: BackendState::Stopped,
        ..BackendInfo::default()
    })
}

/// The backend a `[commands]` table gives its package: Wheel's command backend, run in the package
/// folder, which reads the table from the manifest and starts again when the manifest changes.
fn command_backend() -> BackendInfo {
    BackendInfo {
        command: wheel_plugin_sdk::commands::BACKEND_COMMAND.to_string(),
        transport: BackendTransport::Stdio,
        restart: "on-failure".to_string(),
        watch: vec![MANIFEST.to_string()],
        state: BackendState::Stopped,
        ..BackendInfo::default()
    }
}

/// Read a manifest's text: its id, version, panes and backend. Unknown tables are tolerated and
/// ignored.
pub(crate) fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let raw: RawManifest = toml::from_str(text).map_err(|e| format!("{MANIFEST}: {e}"))?;
    if !plain_name(&raw.plugin.id) {
        return Err(format!(
            "{MANIFEST}: plugin id {:?} is not one plain name",
            raw.plugin.id
        ));
    }
    let mut seen = BTreeSet::new();
    let mut panes = Vec::new();
    for pane in raw.pane {
        if !plain_name(&pane.id) {
            return Err(format!(
                "{MANIFEST}: pane id {:?} is not one plain name",
                pane.id
            ));
        }
        if !seen.insert(pane.id.clone()) {
            return Err(format!("{MANIFEST}: pane id {:?} appears twice", pane.id));
        }
        let path = match (&pane.page, &pane.script, &pane.items) {
            (Some(page), None, None) => Some(("page", page)),
            (None, Some(script), None) => Some(("script", script)),
            (None, None, Some(feed)) if feed.split_once('.').is_some_and(|(p, n)| !p.is_empty() && !n.is_empty()) => None,
            _ => return Err(format!("{MANIFEST}: pane {:?} needs one of a page, a script or an items feed (<plugin>.<name>)", pane.id)),
        };
        if let Some((what, path)) = path.filter(|(_, path)| !inside_package(path)) {
            return Err(format!(
                "{MANIFEST}: the {what} of pane {:?}, {path:?}, must be a path inside the package folder",
                pane.id
            ));
        }
        if pane.page.is_none() && !pane.watch.is_empty() {
            return Err(format!("{MANIFEST}: pane {:?} has a watch list and no page to reload", pane.id));
        }
        if let Some(bad) = pane.watch.iter().find(|w| !inside_package(w)) {
            return Err(format!(
                "{MANIFEST}: the watch path {bad:?} of pane {:?} must be a path inside the package folder",
                pane.id
            ));
        }
        panes.push(PluginPaneInfo {
            id: pane.id,
            title: pane.title,
            script: pane.script.unwrap_or_default(),
            // A pane that fills a zone reads its own feed.
            items: pane.items.clone(),
            page: pane.page,
            watch: pane.watch,
            reads: pane.reads.into_iter().chain(pane.items).collect(),
            actions: pane.actions,
            description: pane.description.map(|d| d.trim().to_string()).filter(|d| !d.is_empty()),
        });
    }
    let views = parse_views(raw.view)?;
    let backend = match (raw.backend, raw.commands.is_some()) {
        (Some(_), true) => {
            return Err(format!(
                "{MANIFEST}: a package has a [backend] or a [commands] table, not both"
            ))
        }
        (Some(b), false) => Some(parse_backend(b)?),
        (None, true) => {
            wheel_plugin_sdk::commands::from_manifest(text).map_err(|e| format!("{MANIFEST}: {e}"))?;
            Some(command_backend())
        }
        (None, false) => None,
    };
    let links = parse_links(raw.link, backend.is_some())?;
    let agent_actions = raw.agent.map(|a| a.actions).unwrap_or_default();
    if let Some(bad) = agent_actions.iter().find(|a| a.is_empty() || a.contains('.')) {
        return Err(format!(
            "{MANIFEST}: [agent] action {bad:?} is not one action name (no plugin prefix, no dot)"
        ));
    }
    if !agent_actions.is_empty() && backend.is_none() {
        return Err(format!("{MANIFEST}: [agent] actions need a [backend] or a [commands] table"));
    }
    Ok(Manifest {
        id: raw.plugin.id,
        version: raw.plugin.version,
        icon: raw.plugin.icon.map(|i| i.trim().to_string()).filter(|i| !i.is_empty()),
        panes,
        views,
        backend,
        agent_actions,
        links,
    })
}

/// A package from its manifest text; a manifest that does not parse lists the package under
/// `fallback_id` with the reason and no panes.
fn package(text: Result<String, String>, fallback_id: &str, scope: PluginScope, files: Files) -> Package {
    let dir = match &files {
        Files::Dir(dir) => Some(dir.display().to_string()),
        Files::Builtin(_) => None,
    };
    let info = match text.and_then(|t| parse_manifest(&t)) {
        Ok(manifest) => PluginInfo {
            id: manifest.id,
            version: manifest.version,
            scope,
            dir,
            icon: manifest.icon,
            panes: manifest.panes,
            views: manifest.views,
            backend: manifest.backend,
            agent_actions: manifest.agent_actions,
            links: manifest.links,
            error: None,
        },
        Err(error) => PluginInfo {
            id: fallback_id.to_string(),
            version: String::new(),
            scope,
            dir,
            icon: None,
            panes: Vec::new(),
            views: Vec::new(),
            backend: None,
            agent_actions: Vec::new(),
            links: Vec::new(),
            error: Some(error),
        },
    };
    Package { info, files }
}

/// Every package folder under `root`, by folder name. A folder with no manifest is not a package.
fn scan(root: &Path, scope: PluginScope) -> Vec<Package> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.into_iter().filter_map(|dir| load(dir, scope)).collect()
}

/// The package in folder `dir`; none with no manifest.
pub(crate) fn load(dir: PathBuf, scope: PluginScope) -> Option<Package> {
    let name = dir.file_name()?.to_str()?.to_string();
    let manifest = dir.join(MANIFEST);
    if !manifest.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&manifest)
        .map_err(|e| format!("{} cannot be read: {e}", manifest.display()));
    Some(package(text, &name, scope, Files::Dir(dir)))
}

fn builtin_packages() -> Vec<Package> {
    BUILTINS
        .iter()
        .map(|(id, files)| {
            let text = files
                .iter()
                .find(|(name, _)| *name == MANIFEST)
                .map(|(_, text)| text.to_string())
                .ok_or_else(|| format!("built-in {id} has no {MANIFEST}"));
            package(text, id, PluginScope::Builtin, Files::Builtin(files))
        })
        .collect()
}

/// The folder of a project's plugin packages.
pub(crate) fn project_plugins(space_dir: &str) -> PathBuf {
    Path::new(space_dir).join(".wheel").join("plugins")
}

/// The project plugin folders of a space whose directory is `space_dir`, nearest first: its own,
/// then the one beside each `wheel.toml` above it ([`crate::spaces::project_files`]).
pub(crate) fn project_plugin_dirs(space_dir: &str) -> Vec<PathBuf> {
    crate::spaces::project_files(space_dir)
        .iter()
        .filter_map(|file| Some(project_plugins(file.parent()?.to_str()?)))
        .collect()
}

/// Every package for a space whose directory is `space_dir` (None: no project), project then
/// machine then built-in. A project package whose id a nearer project folder has is left out.
pub(crate) fn discover(space_dir: Option<&str>, machine_dir: &Path) -> Vec<Package> {
    let mut all: Vec<Package> = Vec::new();
    // A `wheel.toml` in the home folder makes `~/.wheel/plugins` look like a project's folder too.
    let machine = real_path(machine_dir);
    for dir in space_dir.map(project_plugin_dirs).unwrap_or_default().into_iter().filter(|d| real_path(d) != machine) {
        for package in scan(&dir, PluginScope::Project) {
            if !all.iter().any(|p| p.info.id == package.info.id) {
                all.push(package);
            }
        }
    }
    all.extend(scan(machine_dir, PluginScope::Machine));
    all.extend(builtin_packages());
    all
}

/// Whether `name` matches `pattern`, where `*` matches any run of characters (none, or dots
/// included) and nothing else is special: how a pane's `reads` and `actions` name feeds and actions.
pub(crate) fn glob_match(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// The package an id resolves to: the first carrying it.
pub(crate) fn resolve<'a>(packages: &'a [Package], id: &str) -> Result<&'a Package, String> {
    let found = packages
        .iter()
        .find(|p| p.info.id == id)
        .ok_or_else(|| format!("no plugin {id} for this space"))?;
    match &found.info.error {
        Some(error) => Err(format!("plugin {id} cannot be used: {error}")),
        None => Ok(found),
    }
}

/// The pane `pane_id` of `package`.
fn find_pane<'a>(package: &'a Package, pane_id: &str) -> Result<&'a PluginPaneInfo, String> {
    package
        .info
        .panes
        .iter()
        .find(|p| p.id == pane_id)
        .ok_or_else(|| format!("plugin {} has no pane {pane_id}", package.info.id))
}

/// The entry a script host runs, as a pane entry: its `[[pane]]`, or for a view its `[[view]]`'s
/// script, reads and actions, which wheeld checks the same way.
pub(crate) fn find_entry(package: &Package, view: bool, id: &str) -> Result<PluginPaneInfo, String> {
    if !view {
        return find_pane(package, id).cloned();
    }
    let v = package
        .info
        .views
        .iter()
        .find(|v| v.id == id)
        .ok_or_else(|| format!("plugin {} has no view {id}", package.info.id))?;
    Ok(PluginPaneInfo {
        id: v.id.clone(),
        title: v.title.clone(),
        script: v.script.clone(),
        items: None,
        page: None,
        watch: Vec::new(),
        reads: v.reads.clone(),
        actions: v.actions.clone(),
        description: None,
    })
}

/// What runs a plugin script: a plugin pane, a view of a space
/// named by its address ([`wheel_proto::view_address`]), or a pane on another server reading this
/// machine's plugin through a client ([`wheel_proto::plugin_address`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostKind {
    Pane,
    View,
    Remote,
}

/// A script host resolved: its space, the space's directory, and the plugin and entry it shows.
#[derive(Debug, Clone)]
pub(crate) struct Host {
    pub space: String,
    /// The project the plugin resolves in.
    pub cwd: String,
    /// The folder the script's `data.cwd` names, as the Mac client gives it: the pane's own as
    /// stored, not its project; empty for a pane that holds none.
    pub dir: String,
    pub plugin: String,
    pub entry: String,
    pub kind: HostKind,
}

impl Host {
    /// What a client gives the script's `view` as `data` beside its feeds, for the pane `pane`.
    pub fn context(&self, pane: &str) -> serde_json::Map<String, serde_json::Value> {
        let text = |v: &str| if v.is_empty() { serde_json::Value::Null } else { v.into() };
        [("pane", pane), ("space", &self.space), ("cwd", &self.dir), ("plugin", &self.plugin), ("plugin_pane", &self.entry)]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), text(v)))
            .collect()
    }
}

/// The host `pane` names: a pane id, a view's address or a plugin address. A view's or a plugin
/// address's plugin and entry are checked against the manifest when its entry is read. A plugin
/// address has no space: its plugin resolves among this machine's packages, from the home folder.
pub(crate) fn script_host(spaces: &Spaces, pane: &str) -> Result<Host, String> {
    if let Some((plugin, entry)) = wheel_proto::parse_plugin_address(pane) {
        return Ok(Host {
            space: String::new(),
            cwd: std::env::var("HOME").unwrap_or_else(|_| "/".into()),
            dir: String::new(),
            plugin: plugin.to_string(),
            entry: entry.to_string(),
            kind: HostKind::Remote,
        });
    }
    // A window row runs one of the plugin's `[[pane]]`s for a space, checked as a plugin pane is.
    if let Some((space, plugin, entry)) = wheel_proto::parse_row_address(pane) {
        let found = spaces.spaces.iter().find(|s| s.id == space).ok_or_else(|| format!("no space {space}"))?;
        return Ok(Host {
            space: found.id.clone(),
            cwd: found.dir(),
            dir: found.first_cwd().unwrap_or_default().to_owned(),
            plugin: plugin.to_string(),
            entry: entry.to_string(),
            kind: HostKind::Pane,
        });
    }
    // An agent pane's footer runs one of the plugin's `[[pane]]`s in the pane's space.
    if let Some((agent_pane, plugin, entry)) = wheel_proto::parse_footer_address(pane) {
        let (space, _, dir) = crate::spaces::shown_in(spaces, agent_pane).ok_or_else(|| format!("no pane {agent_pane}"))?;
        return Ok(Host {
            space: space.id.clone(),
            cwd: dir,
            dir: space.pane_cwd(agent_pane).unwrap_or_default().to_owned(),
            plugin: plugin.to_string(),
            entry: entry.to_string(),
            kind: HostKind::Pane,
        });
    }
    if let Some((space, plugin, view)) = wheel_proto::parse_view_address(pane) {
        let found = spaces.spaces.iter().find(|s| s.id == space).ok_or_else(|| format!("no space {space}"))?;
        return Ok(Host {
            space: found.id.clone(),
            cwd: found.dir(),
            dir: found.first_cwd().unwrap_or_default().to_owned(),
            plugin: plugin.to_string(),
            entry: view.to_string(),
            kind: HostKind::View,
        });
    }
    let (space, kind, dir) = crate::spaces::shown_in(spaces, pane).ok_or_else(|| format!("no pane {pane}"))?;
    let (plugin, entry) = shown_plugin(kind).ok_or_else(|| format!("{pane} is not a plugin pane"))?;
    Ok(Host {
        space: space.id.clone(),
        cwd: dir,
        dir: space.pane_cwd(pane).unwrap_or_default().to_owned(),
        plugin,
        entry,
        kind: HostKind::Pane,
    })
}

/// Whether `kind` is a terminal pane an agent runs in now, as wheeld's sampler saw it: `None`
/// for a pane that is no terminal.
pub(crate) fn terminal_runs_agent(kind: &PaneKind) -> Option<bool> {
    match kind {
        PaneKind::Terminal { agent, .. } => Some(agent.is_some()),
        _ => None,
    }
}

/// The space id and directory of `pane` while it holds an agent (an agent pane, or a terminal one
/// runs in), which may invoke the actions a package's `[agent] actions` grant (ADR-0045). `None`
/// when `pane` is neither; an error when it is a terminal with no agent running.
pub(crate) fn agent_caller(spaces: &Spaces, pane: &str) -> Option<Result<(String, String), String>> {
    let (space, kind, dir) = crate::spaces::shown_in(spaces, pane)?;
    let agent = match kind {
        PaneKind::Agent { .. } => true,
        _ => terminal_runs_agent(kind)?,
    };
    Some(match agent {
        true => Ok((space.id.clone(), dir)),
        false => Err(format!("{pane} is a terminal pane with no agent running in it, so it may invoke no plugin action")),
    })
}

/// The views a space offers, given the packages it can use (in [`discover`] order): every
/// `[[view]]` of the package each id resolves to, packages in that order and views in file order.
pub(crate) fn views_of(space: &str, packages: &[Package]) -> Vec<ViewInfo> {
    let mut ids = BTreeSet::new();
    packages
        .iter()
        // The first package carrying an id is the one it resolves to, broken or not.
        .filter(|p| ids.insert(p.info.id.clone()) && p.info.error.is_none())
        .flat_map(|p| {
            p.info.views.iter().map(|v| ViewInfo {
                plugin: p.info.id.clone(),
                id: v.id.clone(),
                title: v.title.clone(),
                icon: v.icon.clone(),
                badge: v.badge.clone(),
                scope: p.info.scope,
                address: wheel_proto::view_address(space, &p.info.id, &v.id),
            })
        })
        .collect()
}

/// What a plugin pane runs: its script, and every other `.luau` file of its package keyed by its
/// path in the package, for `require`.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    /// `<plugin>/<script>`, naming the script in error messages.
    pub chunk: String,
    /// The manifest's `title` for the pane, which wheeld shows as the pane's title.
    pub title: String,
    pub source: String,
    pub modules: BTreeMap<String, String>,
}

/// The pane's script and the package's other `.luau` files, together at most [`MAX_SCRIPT`]
/// bytes. A file a symlink carries out of the package is never read: the script is refused, a
/// module left out. The flag is true when a file read may still be being written
/// ([`just_written`]), so what was read must not be sent on.
fn read_script(package: &Package, pane: &PluginPaneInfo) -> Result<(Script, bool), String> {
    if pane.page.is_some() {
        return Err(format!("{}/{} is a web page and runs no script", package.info.id, pane.id));
    }
    let chunk = format!("{}/{}", package.info.id, pane.script);
    let too_large = || format!("cannot read {chunk}: the script and the package's Luau files are larger than 1 MB");
    let want = Path::new(&pane.script);
    let mut unsettled = false;
    let (source, modules) = match &package.files {
        Files::Builtin(files) => {
            let source = files
                .iter()
                .find(|(name, _)| Path::new(name) == want)
                .map(|(_, text)| text.to_string())
                .ok_or_else(|| format!("cannot read {chunk}: no such file"))?;
            let modules = files
                .iter()
                .filter(|(name, _)| name.ends_with(".luau") && Path::new(name) != want)
                .map(|(name, text)| (name.to_string(), text.to_string()))
                .collect();
            (source, modules)
        }
        Files::Dir(dir) => {
            let root = dir
                .canonicalize()
                .map_err(|e| format!("cannot read {chunk}: {e}"))?;
            // A symlink must not carry the script out of the package folder.
            let real = dir
                .join(&pane.script)
                .canonicalize()
                .map_err(|e| format!("cannot read {chunk}: {e}"))?;
            if !real.starts_with(&root) {
                return Err(format!("cannot read {chunk}: it is outside the package folder"));
            }
            let source = read_capped(&real, MAX_SCRIPT).map_err(|e| format!("cannot read {chunk}: {e}"))?;
            unsettled = just_written(&real);
            if source.len() as u64 > MAX_SCRIPT {
                return Err(too_large());
            }
            let mut modules = BTreeMap::new();
            let mut walk = Walk {
                root: &root,
                script: &real,
                left: MAX_SCRIPT - source.len() as u64,
                entries: 0,
                unsettled: false,
            };
            walk.folder(&root, 0, &mut modules).map_err(|TooLarge| too_large())?;
            unsettled |= walk.unsettled;
            if walk.entries > MODULE_ENTRIES {
                tracing::warn!(%chunk, "the package has more than {MODULE_ENTRIES} entries; modules past them are left out");
            }
            (source, modules)
        }
    };
    if (source.len() + modules.values().map(String::len).sum::<usize>()) as u64 > MAX_SCRIPT {
        return Err(too_large());
    }
    let script = Script {
        chunk,
        title: pane.title.clone(),
        source,
        modules,
    };
    Ok((script, unsettled))
}

/// Whether `path` changed less than [`DEBOUNCE`] ago: a writer may have truncated it and not
/// filled it yet, with no event for that delivered. A time in the future counts as settled.
fn just_written(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < DEBOUNCE)
}

/// Reads at most `cap + 1` bytes of `path`, so an oversized file is noticed without reading it all.
fn read_capped(path: &Path, cap: u64) -> std::io::Result<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path).and_then(|f| f.take(cap + 1).read_to_string(&mut text))?;
    Ok(text)
}

/// The package's Luau files come to more than [`MAX_SCRIPT`] with the script.
struct TooLarge;

/// Folders a package's modules are never looked for in: hidden ones, and the ones a backend
/// installs packages or writes its build into.
pub(crate) fn skipped_folder(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "node_modules" | "target" | "build" | "dist" | "vendor")
}

/// How deep below the package folder modules are looked for.
pub(crate) const MODULE_DEPTH: usize = 8;

/// The most folder entries one look for modules visits; past it the rest are left out.
pub(crate) const MODULE_ENTRIES: usize = 10_000;

/// One look for a package's modules.
struct Walk<'a> {
    root: &'a Path,
    /// The pane's own script, which is not a module.
    script: &'a Path,
    /// Bytes still allowed.
    left: u64,
    /// Folder entries visited.
    entries: usize,
    /// Whether a module read was [`just_written`].
    unsettled: bool,
}

impl Walk<'_> {
    /// Adds every `.luau` file under `dir` but the script to `modules`, keyed by its path below
    /// the root with `/` separators. Symlinked folders are not entered; a symlinked file that
    /// resolves outside the root, and a folder or file that cannot be read, are left out.
    fn folder(&mut self, dir: &Path, depth: usize, modules: &mut BTreeMap<String, String>) -> Result<(), TooLarge> {
        let mut entries: Vec<_> = match std::fs::read_dir(dir) {
            Ok(read) => read.filter_map(Result::ok).collect(),
            Err(e) => {
                tracing::warn!(dir = %dir.display(), error = %e, "a plugin package folder cannot be read; its modules are left out");
                return Ok(());
            }
        };
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            self.entries += 1;
            if self.entries > MODULE_ENTRIES {
                return Ok(());
            }
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                if depth < MODULE_DEPTH && !skipped_folder(name) {
                    self.folder(&path, depth + 1, modules)?;
                }
                continue;
            }
            if !name.ends_with(".luau") {
                continue;
            }
            let Ok(real) = path.canonicalize() else { continue };
            if real == self.script || !real.starts_with(self.root) || !real.is_file() {
                continue;
            }
            let Ok(key) = path.strip_prefix(self.root) else { continue };
            let key: Vec<&str> = key.components().filter_map(|c| c.as_os_str().to_str()).collect();
            let key = key.join("/");
            let read = read_capped(&real, self.left);
            // Also on a failed read: a half-written file can end inside a character.
            self.unsettled |= just_written(&real);
            let text = match read {
                Ok(text) => text,
                Err(e) => {
                    tracing::warn!(module = %key, error = %e, "a plugin module cannot be read; it is left out");
                    continue;
                }
            };
            if text.len() as u64 > self.left {
                return Err(TooLarge);
            }
            self.left -= text.len() as u64;
            modules.insert(key, text);
        }
        Ok(())
    }
}

/// One plugin pane of the layout: where it is and what it shows.
struct PluginPane {
    pane: String,
    /// It draws another pane, which its page reloads with.
    mirror: bool,
    cwd: String,
    plugin: String,
    plugin_pane: String,
}

impl PluginPane {
    fn shows(&self) -> (String, String) {
        (self.plugin.clone(), self.plugin_pane.clone())
    }

    /// Whether `kind` is still the plugin pane this one was read for, so a read that a kind change
    /// overtook titles nothing.
    fn is(&self, kind: &PaneKind) -> bool {
        matches!(kind, PaneKind::Plugin { plugin, pane, .. } if *plugin == self.plugin && *pane == self.plugin_pane)
    }
}

fn plugin_panes_of(spaces: &Spaces) -> Vec<PluginPane> {
    spaces
        .spaces
        .iter()
        .flat_map(|space| {
            space_panes(space).into_iter().filter_map(|(pane, own)| {
                // A mirror of a plugin pane is watched under its own id, in its source's space.
                let (_, kind, dir) = crate::spaces::shown_in(spaces, pane)?;
                let (plugin, plugin_pane) = shown_plugin(kind)?;
                Some(PluginPane {
                    pane: pane.to_string(),
                    mirror: matches!(own, PaneKind::Mirror { .. }),
                    cwd: dir,
                    plugin,
                    plugin_pane,
                })
            })
        })
        .collect()
}

/// One folder the watch covers: the folder, whether the watch is recursive, and the folder's inode
/// when the watch started, so a folder deleted and made again (a watch on the old one is dead) is a
/// different target.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    path: PathBuf,
    recursive: bool,
    inode: u64,
}

/// The running watch: the folders it covers, and the task that owns its watchers.
pub(crate) struct Watch {
    targets: Vec<Target>,
    /// What the task reads next, as an event tells it.
    wake: mpsc::UnboundedSender<Changed>,
    task: JoinHandle<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// How long a burst of file events is gathered before the scripts are read.
const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(100);

/// The longest the scripts wait for the folders to go quiet after an event before they are read.
const QUIET_MAX: std::time::Duration = std::time::Duration::from_secs(1);

/// The largest script wheeld sends: 1 MB.
const MAX_SCRIPT: u64 = 1024 * 1024;

fn inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map_or(0, |m| m.ino())
}

/// `path` with symlinks resolved as far as it exists; the part that does not exist stays as it is.
pub(crate) fn real_path(path: &Path) -> PathBuf {
    let Some(ancestor) = path.ancestors().find(|a| a.exists()) else {
        return path.to_path_buf();
    };
    let rest = path.strip_prefix(ancestor).unwrap_or(Path::new(""));
    let real = ancestor.canonicalize().unwrap_or_else(|_| ancestor.to_path_buf());
    // Joining nothing would end the path in a `/`.
    if rest.as_os_str().is_empty() { real } else { real.join(rest) }
}

/// The real folders the package links in `plugins` point to.
fn linked_packages(plugins: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(plugins) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_symlink()))
        .filter_map(|e| e.path().canonicalize().ok())
        .filter(|p| p.is_dir())
        .collect()
}

/// What to watch for the wanted folders: each one that exists, recursively; one that does not,
/// through its nearest existing ancestor, non-recursively, which sees the next folder on the way
/// appear. The watched folder's parent is watched too, non-recursively: a watch on a folder
/// that is deleted reports nothing, but its parent reports the deletion.
fn watch_targets(wanted: &[PathBuf]) -> Vec<Target> {
    let mut targets = Vec::new();
    for dir in wanted {
        let Some(base) = dir.ancestors().find(|a| a.is_dir()) else {
            continue;
        };
        let mut push = |path: &Path, recursive: bool| {
            targets.push(Target { path: path.to_path_buf(), recursive, inode: inode(path) });
        };
        push(base, base == dir.as_path());
        if let Some(parent) = base.parent().filter(|p| p.is_dir()) {
            push(parent, false);
        }
    }
    targets.sort_by(|a, b| a.path.cmp(&b.path).then(b.recursive.cmp(&a.recursive)));
    targets.dedup_by(|b, a| a.path == b.path);
    targets
}

impl AppState {
    /// The folder of this machine's plugin packages, beside the machine `wheel.toml`.
    pub(crate) fn machine_plugins(&self) -> PathBuf {
        self.machine_file
            .parent()
            .map_or_else(|| PathBuf::from("plugins"), |p| p.join("plugins"))
    }

    /// The project folder a plugin lookup is for: `dir`, else `pane`'s project, else `space`'s.
    pub(crate) fn plugin_lookup_dir(&self, space: Option<&str>, pane: Option<&str>, dir: Option<&str>) -> Result<Option<String>, String> {
        Ok(match (dir, space, pane) {
            (Some(dir), _, _) => Some(crate::spaces::project_root(&crate::dirs::expand_home(dir))),
            (None, None, Some(pane)) => Some(self.pane_project(pane)?),
            (None, space, _) => match self.settings_space(space)? {
                Some((id, cwd)) => Some(self.project_of(&id, pane, cwd)?),
                None => None,
            },
        })
    }

    /// What an agent needs to use plugin `plugin`: its panes with their descriptions, and each
    /// action its `[agent] actions` grant with the help its backend sent in `initialize`. A package
    /// that grants actions has its backend started when it is not running, as `plugin_action`
    /// starts it.
    pub async fn plugin_help(
        &self,
        plugin: &str,
        space: Option<String>,
        pane: Option<String>,
        dir: Option<String>,
    ) -> Result<PluginHelp, String> {
        let state = self.me.upgrade().ok_or("wheeld is stopping")?;
        let id = plugin.to_string();
        let (cwd, info) = tokio::task::spawn_blocking(move || {
            let cwd = state.plugin_lookup_dir(space.as_deref(), pane.as_deref(), dir.as_deref())?;
            let packages = discover(cwd.as_deref(), &state.machine_plugins());
            resolve(&packages, &id).map(|p| (cwd, p.info.clone()))
        })
        .await
        .map_err(|e| format!("plugin lookup failed: {e}"))??;
        let mut said = BTreeMap::new();
        let mut backend_error = None;
        if !info.agent_actions.is_empty() {
            let started = async {
                let source = self.backend_source(cwd.as_deref(), plugin).await?;
                self.backends.ensure(self, &source, cwd.as_deref().unwrap_or("")).await
            };
            match started.await {
                Ok(backend) => said = backend.help(),
                Err(why) => backend_error = Some(why),
            }
        }
        let actions = info
            .agent_actions
            .iter()
            .map(|name| AgentActionHelp { name: name.clone(), help: said.get(name).cloned() })
            .collect();
        Ok(PluginHelp { id: info.id, panes: info.panes, actions, backend_error })
    }

    /// Every package a space can use, and every `[[external_backend]]` it can read. A package
    /// whose id an external backend has reports that backend in place of its own `[backend]`; an
    /// external backend with no package of its id is listed by itself, with its `wheel.toml` as
    /// its folder and no panes.
    pub fn plugin_ls(&self, space: Option<&str>, pane: Option<&str>, dir: Option<&str>) -> Result<Vec<PluginInfo>, String> {
        let cwd = self.plugin_lookup_dir(space, pane, dir)?;
        let externals = crate::external_backends::resolve(&self.machine_file, cwd.as_deref());
        let mut out: Vec<PluginInfo> = discover(cwd.as_deref(), &self.machine_plugins())
            .into_iter()
            .map(|p| {
                let mut info = p.info.clone();
                if let Some(ext) = externals.iter().find(|e| e.id == info.id) {
                    info.backend = Some(self.backends.external_info(ext));
                } else if let Some(backend) = &mut info.backend {
                    self.backends.overlay(&p.key(), backend);
                } else if info.error.is_some() {
                    // The manifest stopped parsing, but its process may still run.
                    info.backend = self.backends.live_info(&p.key());
                }
                info
            })
            .collect();
        for ext in &externals {
            if !out.iter().any(|p| p.id == ext.id) {
                out.push(PluginInfo {
                    id: ext.id.clone(),
                    version: String::new(),
                    scope: ext.scope,
                    dir: Some(ext.file.display().to_string()),
                    icon: None,
                    panes: Vec::new(),
                    views: Vec::new(),
                    backend: Some(self.backends.external_info(ext)),
                    links: Vec::new(),
                    agent_actions: Vec::new(),
                    error: None,
                });
            }
        }
        Ok(out)
    }

    /// The package and pane that `plugin`/`plugin_pane` mean in a space whose directory is `cwd`.
    /// Returns the pane's page as the layout carries it, none for a script.
    pub(crate) fn plugin_check(&self, cwd: &str, plugin: &str, plugin_pane: &str) -> Result<Option<String>, String> {
        let packages = discover(Some(cwd), &self.machine_plugins());
        let package = resolve(&packages, plugin)?;
        find_pane(package, plugin_pane).map(|p| p.page.as_deref().map(page_path))
    }

    /// The script a plugin pane shows, read now, with the host it runs in. It records nothing:
    /// only the watch decides what clients last had.
    pub(crate) fn plugin_source(&self, pane: &str) -> Result<(Host, Script), String> {
        let host = script_host(&self.spaces.lock().unwrap(), pane)?;
        let script = self.plugin_script(&host.cwd, &host.plugin, &host.entry, host.kind == HostKind::View)?;
        Ok((host, script))
    }

    fn plugin_script(&self, cwd: &str, plugin: &str, entry: &str, view: bool) -> Result<Script, String> {
        let packages = discover(Some(cwd), &self.machine_plugins());
        let package = resolve(&packages, plugin)?;
        // Sent as read: the watch pushes the script again if the file changes under it.
        read_script(package, &find_entry(package, view, entry)?).map(|(script, _)| script)
    }

    /// Every space's views now, by space id, for the `status` reply.
    pub(crate) async fn view_lists(&self) -> BTreeMap<String, Vec<ViewInfo>> {
        let spaces: Vec<(String, String)> = self
            .spaces
            .lock()
            .unwrap()
            .spaces
            .iter()
            .map(|s| (s.id.clone(), s.dir()))
            .collect();
        let machine = self.machine_plugins();
        // Reading a project folder can stall on a guarded or synced volume.
        tokio::task::spawn_blocking(move || {
            spaces.iter().map(|(id, cwd)| (id.clone(), views_of(id, &discover(Some(cwd), &machine)))).collect()
        })
        .await
        .unwrap_or_default()
    }

    /// Tell every client each space whose views changed (`views_changed`), and send the script of
    /// each view whose script or modules changed since it was last read. A view read for the first
    /// time is remembered, not sent: a client asks `plugin_source` when it shows the view. A view
    /// whose script cannot be read keeps the last one, so the next good read is sent. A view no
    /// space lists any more ends its embedded pages. Blocking. Returns whether a script was
    /// [`just_written`] and so neither kept nor sent: it must be read again.
    fn views_broadcast(&self) -> bool {
        let spaces: Vec<(String, String)> = self
            .spaces
            .lock()
            .unwrap()
            .spaces
            .iter()
            .map(|s| (s.id.clone(), s.dir()))
            .collect();
        let machine = self.machine_plugins();
        let mut lists = Vec::new();
        let mut scripts = Vec::new();
        let mut unsettled = false;
        for (space, cwd) in &spaces {
            let packages = discover(Some(cwd), &machine);
            let views = views_of(space, &packages);
            for view in &views {
                let read = resolve(&packages, &view.plugin)
                    .and_then(|p| read_script(p, &find_entry(p, true, &view.id)?));
                match read {
                    Ok((script, false)) => scripts.push((view.clone(), script)),
                    Ok((_, true)) => {
                        unsettled = true;
                        // Never read before: the settled read is sent, as a client may have asked meanwhile.
                        self.view_seen.lock().unwrap().entry(view.address.clone()).or_insert(None);
                    }
                    Err(e) => tracing::warn!(view = %view.address, error = %e, "a view's script cannot be read; clients keep the last source"),
                }
            }
            lists.push((space.clone(), views));
        }
        let listed: BTreeSet<String> = lists.iter().flat_map(|(_, views)| views.iter().map(|v| v.address.clone())).collect();
        let ended: Vec<String> = self
            .embed_pages
            .lock()
            .unwrap()
            .values()
            .filter(|p| wheel_proto::parse_view_address(&p.pane).is_some() && !listed.contains(&p.pane))
            .map(|p| p.pane.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for address in ended {
            self.drop_embed_pages(&address, 0);
        }
        let changed: Vec<(String, Vec<ViewInfo>)> = {
            let mut told = self.views_told.lock().unwrap();
            told.retain(|space, _| spaces.iter().any(|(id, _)| id == space));
            let changed: Vec<_> = lists.into_iter().filter(|(space, views)| told.get(space) != Some(views)).collect();
            for (space, views) in &changed {
                told.insert(space.clone(), views.clone());
            }
            changed
        };
        for (space, views) in changed {
            tracing::info!(%space, count = views.len(), "views changed");
            let _ = self.global.send(ServerMsg::ViewsChanged { space, views });
        }
        let mut seen = self.view_seen.lock().unwrap();
        seen.retain(|address, _| listed.contains(address));
        for (view, script) in scripts {
            let first = !seen.contains_key(&view.address);
            if seen.get(&view.address).and_then(Option::as_ref) == Some(&script) {
                continue;
            }
            seen.insert(view.address.clone(), Some(script.clone()));
            if first {
                continue;
            }
            tracing::info!(view = %view.address, chunk = %script.chunk, bytes = script.source.len(), "view script changed; sent to clients");
            let _ = self.global.send(ServerMsg::PluginSource {
                req: None,
                pane: view.address,
                plugin: view.plugin,
                plugin_pane: view.id,
                chunk: script.chunk,
                source: script.source,
                modules: script.modules,
            });
        }
        unsettled
    }

    /// Bring the plugin watch up to date with the panes that exist now, on a blocking thread
    /// (it reads folders and scripts), so the caller may hold the spaces lock. Does nothing
    /// outside the tokio runtime.
    pub fn sync_plugin_watch(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if let Some(state) = self.me.upgrade() {
            drop(runtime.spawn_blocking(move || state.plugin_sync(false)));
        }
    }

    /// [`AppState::sync_plugin_watch`], returning when the watch is up to date.
    pub async fn sync_plugin_watch_now(&self) {
        if let Some(state) = self.me.upgrade() {
            let _ = tokio::task::spawn_blocking(move || state.plugin_sync(false)).await;
        }
    }

    /// What a plugin pane shows, read now: its script, or its page and the files that reload it.
    /// The flag is [`read_script`]'s.
    fn plugin_shown(&self, p: &PluginPane) -> Result<(Shown, bool), String> {
        let packages = discover(Some(&p.cwd), &self.machine_plugins());
        let package = resolve(&packages, &p.plugin)?;
        let entry = find_pane(package, &p.plugin_pane)?;
        match &entry.page {
            None => read_script(package, entry).map(|(script, unsettled)| (Shown::Script(script), unsettled)),
            Some(page) => Ok((Shown::Page { title: entry.title.clone(), page: page.clone(), files: page_files(package, entry), backend: backend_files(package) }, false)),
        }
    }

    /// Plugin pane `pane`'s page was told to reload for a cause of its own (its backend runs anew, its
    /// folder moved): keep what it is made of now, so a later wheeld does not take that for a change
    /// that was missed.
    pub(crate) fn plugin_page_told(&self, pane: &str) {
        let Some(state) = self.me.upgrade() else { return };
        let pane = pane.to_string();
        tokio::task::spawn_blocking(move || {
            let found = plugin_panes_of(&state.spaces.lock().unwrap()).into_iter().find(|p| p.pane == pane);
            if let Some(digest) = found.and_then(|p| state.plugin_shown(&p).ok()).and_then(|(shown, _)| shown.digest()) {
                state.page_told(&pane, PLUGIN_PART, digest);
            }
        });
    }

    /// The backend of package `key` is up: reload each of its pages that no instance of this wheeld
    /// answered and that is not made of what it showed. Blocking.
    pub(crate) fn unanswered_plugin_pages(&self, key: &str) {
        let panes = plugin_panes_of(&self.spaces.lock().unwrap());
        for p in panes.iter().filter(|p| !p.mirror) {
            if self.page_backends.lock().unwrap().contains_key(&p.pane) || self.package_key(p).as_deref() != Some(key) {
                continue;
            }
            if let Some(digest) = self.plugin_shown(p).ok().and_then(|(shown, _)| shown.digest()) {
                self.page_shows(&p.pane, PLUGIN_PART, digest);
            }
        }
    }

    fn package_key(&self, p: &PluginPane) -> Option<String> {
        resolve(&discover(Some(&p.cwd), &self.machine_plugins()), &p.plugin).ok().map(|package| package.key())
    }

    /// Whether this wheeld ever started the backend of `p`'s package, which then watches its files.
    fn backend_ran(&self, p: &PluginPane) -> bool {
        self.package_key(p).is_some_and(|key| self.backends.live_info(&key).is_some())
    }

    /// Put on plugin pane `p` the page its manifest names, if any, and its title.
    fn mark_shown(&self, p: &PluginPane, shown: &Shown) {
        self.mark_page(shown.page(), |id, kind| id == p.pane && p.is(kind));
        self.retitle(Some(shown.title().to_string()), |id, kind| id == p.pane && p.is(kind));
    }

    /// The page plugin pane `pane` shows, read from the manifest now; none for a pane that is no
    /// plugin pane or runs a script. Blocking.
    pub(crate) fn plugin_page(&self, pane: &str) -> Option<Result<PluginPage, String>> {
        let (host, marked) = {
            let spaces = self.spaces.lock().unwrap();
            let marked = match crate::spaces::shown_in(&spaces, pane)?.1 {
                PaneKind::Plugin { page, .. } => page.is_some(),
                _ => return None,
            };
            (script_host(&spaces, pane).ok()?, marked)
        };
        let externals = crate::external_backends::resolve(&self.machine_file, Some(&host.cwd));
        let external = externals.iter().any(|e| e.id == host.plugin);
        let packages = discover(Some(&host.cwd), &self.machine_plugins());
        let found = resolve(&packages, &host.plugin).and_then(|p| find_pane(p, &host.entry).map(|e| (p, e)));
        match found {
            Ok((package, entry)) => entry.page.clone().map(|page| Ok(PluginPage { host, page, package: package.clone(), external })),
            // A pane that showed a page says why it no longer can; one that ran a script has its own error.
            Err(why) => marked.then_some(Err(why)),
        }
    }

    /// Forget closed panes, remember the script each new plugin pane shows, and restart the watch
    /// when the folders to watch are not the ones being watched. Blocking. Returns whether a new
    /// watch started, which reads every script once the folders are quiet. A caller that does not
    /// send what changed itself (`broadcasts`) has the watch do it when a folder or package
    /// differs from the last sync's: the event for it then finds nothing new.
    fn plugin_sync(&self, broadcasts: bool) -> bool {
        // One sync at a time; the guard also serializes the swap of the watch.
        let mut watch = self.plugin_watch.lock().unwrap();
        // The layout or a plugin folder changed: a pane may be gone, of another kind, or no
        // longer allowed a feed.
        let _ = self.grants_changed.send(());
        // Read before the panes and views: an event ignored under the last interest is then
        // already in what they read.
        let (wanted, differs) = self.plugin_interest_read();
        self.plugin_census(false);
        let panes = plugin_panes_of(&self.spaces.lock().unwrap());
        {
            let mut seen = self.plugin_seen.lock().unwrap();
            // An entry read for what the pane showed before a kind change is dropped and read again.
            seen.retain(|pane, (shows, _)| panes.iter().any(|p| &p.pane == pane && *shows == p.shows()));
        }
        self.page_backends.lock().unwrap().retain(|pane, _| panes.iter().any(|p| &p.pane == pane));
        for p in &panes {
            let known = self.plugin_seen.lock().unwrap().contains_key(&p.pane);
            if !known {
                if let Ok((shown, _)) = self.plugin_shown(p) {
                    self.mark_shown(p, &shown);
                    if let Some(digest) = shown.digest().filter(|_| !p.mirror) {
                        self.page_shows(&p.pane, PLUGIN_PART, digest);
                    }
                    self.plugin_seen
                        .lock()
                        .unwrap()
                        .entry(p.pane.clone())
                        .or_insert((p.shows(), shown));
                }
            }
        }
        // Every space may offer views, so every space's packages are read and watched.
        let unsettled = self.views_broadcast();
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return false;
        };
        let targets = watch_targets(&wanted);
        if watch.as_ref().map_or(targets.is_empty(), |w| w.targets == targets) {
            if let Some(watch) = watch.as_ref().filter(|_| unsettled || differs && !broadcasts) {
                let _ = watch.wake.send(Changed::all());
            }
            return false;
        }
        if targets.is_empty() {
            *watch = None;
            return false;
        }
        let (mut watchers, wake, mut rx) = match watch_targets_start(&targets, self.plugin_interest.clone()) {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(error = %e, "could not watch the plugin folders; a saved script shows only after the pane reopens");
                return false;
            }
        };
        tracing::info!(folders = targets.len(), "plugin watch started");
        let me = self.me.clone();
        let task = runtime.spawn(async move {
            let _watchers = &mut watchers;
            // The first read takes no event: a save between the last read and this watch raised
            // none.
            let mut again = Some(Changed::all());
            loop {
                let mut changed = match again.take() {
                    Some(changed) => changed,
                    None => match rx.recv().await {
                        Some(changed) => changed,
                        None => return,
                    },
                };
                // Read once the folders have been quiet for DEBOUNCE: a save is often several
                // events, and a read inside one can find a file truncated and not yet written. A
                // folder that is never quiet (a backend's log under it) is read after QUIET_MAX.
                for more in crate::fswatch::settle(&mut rx, DEBOUNCE, QUIET_MAX).await {
                    changed.add(more);
                }
                let Some(state) = me.upgrade() else { return };
                again = tokio::task::spawn_blocking(move || state.plugin_files_changed(changed)).await.ok().flatten();
            }
        });
        *watch = Some(Watch { targets, wake, task });
        true
    }

    /// The folders to watch for plugins, after noting which changes under them matter, and
    /// whether what is noted differs from before.
    fn plugin_interest_read(&self) -> (Vec<PathBuf>, bool) {
        let cwds: Vec<String> = self.spaces.lock().unwrap().spaces.iter().map(|s| s.dir()).collect();
        let mut folders: Vec<PathBuf> = cwds.iter().flat_map(|cwd| project_plugin_dirs(cwd)).collect();
        if !folders.is_empty() {
            folders.push(self.machine_plugins());
        }
        folders.sort();
        folders.dedup();
        // A package that is a symlink is watched where it lives: a file watch does not follow a link.
        let mut wanted: Vec<PathBuf> = folders.iter().flat_map(|d| linked_packages(d)).collect();
        wanted.extend(folders.iter().cloned());
        wanted.sort();
        wanted.dedup();
        // Events name real paths (/private/var, not /var), so compare against those.
        let real = |paths: &[PathBuf]| paths.iter().map(|p| real_path(p)).collect();
        let interest = Interest::read(real(&folders), real(&wanted));
        let mut noted = self.plugin_interest.write().unwrap();
        let differs = *noted != interest;
        *noted = interest;
        (wanted, differs)
    }

    /// Something under a watched folder changed. A change inside packages whose manifests stand
    /// is read for those alone. Else: re-point the watch (a folder may have appeared, or been
    /// removed and made again), then send what changed. A new watch does the read itself.
    /// Returns what to read again, with no new event, when a script was [`just_written`].
    fn plugin_files_changed(&self, changed: Changed) -> Option<Changed> {
        if !changed.all {
            if let Some(unsettled) = self.plugin_packages_changed(&changed.packages) {
                return unsettled.then_some(changed);
            }
        }
        self.plugin_census(true);
        self.link_cache.invalidate_all();
        let unsettled = !self.plugin_sync(true) && self.plugin_broadcast_changes(None);
        unsettled.then(Changed::all)
    }

    /// Send what changed of the packages in `roots`, reading no other. None, having sent
    /// nothing, when one's manifest changed; else whether a script was [`just_written`].
    fn plugin_packages_changed(&self, roots: &BTreeSet<PathBuf>) -> Option<bool> {
        let mut plugins = BTreeSet::new();
        let mut unsettled = false;
        {
            // As a sync holds it, which also reads the packages and the views.
            let _watch = self.plugin_watch.lock().unwrap();
            let (mut links, mut views) = (false, false);
            for root in roots {
                let manifest = self.plugin_interest.write().unwrap().reread(root)?;
                if let Some(info) = manifest {
                    links |= !info.links.is_empty();
                    views |= !info.views.is_empty();
                    plugins.insert(info.id);
                }
            }
            if links {
                self.link_cache.invalidate_all();
            }
            if views {
                unsettled |= self.views_broadcast();
            }
        }
        if !plugins.is_empty() {
            unsettled |= self.plugin_broadcast_changes(Some(&plugins));
        }
        Some(unsettled)
    }

    /// Read each plugin pane's script and modules, of the `only` plugins when given, and send
    /// every client the ones that now differ from what the last broadcast carried. Returns whether
    /// a script was [`just_written`] and so neither kept nor sent.
    fn plugin_broadcast_changes(&self, only: Option<&BTreeSet<String>>) -> bool {
        let mut unsettled = false;
        let panes = plugin_panes_of(&self.spaces.lock().unwrap());
        for p in panes.into_iter().filter(|p| only.is_none_or(|ids| ids.contains(&p.plugin))) {
            let shown = match self.plugin_shown(&p) {
                Ok((read, false)) => read,
                Ok((_, true)) => {
                    unsettled = true;
                    continue;
                }
                Err(e) => {
                    tracing::warn!(pane = %p.pane, error = %e, "a plugin pane cannot be read; clients keep what they show");
                    continue;
                }
            };
            let had = {
                let mut seen = self.plugin_seen.lock().unwrap();
                if seen.get(&p.pane).is_some_and(|(shows, had)| *shows == p.shows() && *had == shown) {
                    continue;
                }
                seen.insert(p.pane.clone(), (p.shows(), shown.clone()))
            };
            self.mark_shown(&p, &shown);
            let digest = shown.digest();
            let backend_only = had.is_some_and(|(_, had)| had.same_page(&shown));
            let script = match shown {
                Shown::Script(script) => script,
                Shown::Page { .. } if p.mirror => continue,
                // A backend that ran restarts for its own files, and its pages reload once it is up.
                Shown::Page { .. } if backend_only && self.backend_ran(&p) => continue,
                Shown::Page { page, .. } => {
                    tracing::info!(pane = %p.pane, plugin = %p.plugin, %page, "plugin page files changed; pages reloaded");
                    self.page_changed(&p.pane, PLUGIN_PART, digest.unwrap_or_default());
                    continue;
                }
            };
            tracing::info!(pane = %p.pane, chunk = %script.chunk, bytes = script.source.len(), modules = script.modules.len(), "plugin script changed; sent to clients");
            let _ = self.global.send(ServerMsg::PluginSource {
                req: None,
                pane: p.pane,
                plugin: p.plugin,
                plugin_pane: p.plugin_pane,
                chunk: script.chunk,
                source: script.source,
                modules: script.modules,
            });
        }
        unsettled
    }
}

/// The watchers, and both ends of what they send the reader.
type Watching = (Vec<crate::fswatch::Handle>, mpsc::UnboundedSender<Changed>, mpsc::UnboundedReceiver<Changed>);

/// Start a watcher per target, sending what each event calls for reading again, when anything.
fn watch_targets_start(
    targets: &[Target],
    interest: Arc<RwLock<Interest>>,
) -> Result<Watching, String> {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut watchers = Vec::new();
    for target in targets {
        let tx = tx.clone();
        let interest = interest.clone();
        let mut watcher = crate::fswatch::watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else { return };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            let interest = interest.read().unwrap();
            let mut changed = Changed::default();
            for path in &event.paths {
                changed.add(interest.touched(path, event.need_rescan()));
            }
            if !changed.is_empty() {
                let _ = tx.send(changed);
            }
        })
        .map_err(|e| e.to_string())?;
        let mode = if target.recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        watcher
            .watch(&target.path, mode)
            .map_err(|e| format!("{}: {e}", target.path.display()))?;
        watchers.push(watcher);
    }
    Ok((watchers, tx, rx))
}

/// What `page_reloads.rs` calls the files of a plugin's page.
const PLUGIN_PART: &str = "plugin";

/// What a plugin pane shows, as clients last had it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Shown {
    Script(Script),
    /// A page: the manifest's title and page, and the files whose change reloads it.
    /// Also those its backend restarts for.
    Page { title: String, page: String, files: Vec<Stamp>, backend: Vec<Stamp> },
}

impl Shown {
    /// A digest of what a page is made of. None for a script, which every client asks for again
    /// when it connects.
    fn digest(&self) -> Option<String> {
        use sha2::Digest;
        let Shown::Page { title, page, files, backend } = self else { return None };
        let at = |(path, len, changed, inode): &Stamp| {
            let changed = changed.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            (path.clone(), *len, changed, *inode)
        };
        let (files, backend): (Vec<_>, Vec<_>) = (files.iter().map(at).collect(), backend.iter().map(at).collect());
        Some(crate::web::hex(&sha2::Sha256::digest(format!("{title:?} {page:?} {files:?} {backend:?}"))))
    }

    /// Whether `other` is the same page but for its backend's files.
    fn same_page(&self, other: &Shown) -> bool {
        match (self, other) {
            (Shown::Page { title, page, files, .. }, Shown::Page { title: t, page: p, files: f, .. }) => title == t && page == p && files == f,
            _ => false,
        }
    }

    fn title(&self) -> &str {
        match self {
            Shown::Script(script) => &script.title,
            Shown::Page { title, .. } => title,
        }
    }

    /// The page's path after `/artifacts/<pane>/`; none for a script.
    fn page(&self) -> Option<String> {
        match self {
            Shown::Script(_) => None,
            Shown::Page { page, .. } => Some(page_path(page)),
        }
    }
}

/// The manifest's `page` as a client writes it in an address.
pub(crate) fn page_path(page: &str) -> String {
    wheel_proto::percent_encode(page.trim_start_matches("./"))
}

/// A file as a watch compares it: its path in the package, length, change time and inode.
type Stamp = (String, u64, Option<std::time::SystemTime>, u64);

/// The page a plugin pane shows and the package it is from.
pub(crate) struct PluginPage {
    pub host: Host,
    /// The manifest's `page`.
    pub page: String,
    pub package: Package,
    /// An `[[external_backend]]` stands in for the package's own.
    pub external: bool,
}

impl PluginPage {
    /// The folder wheeld serves the page from itself: that of a package with no process that
    /// could. `[commands]` run in a process of Wheel's own, which serves no page.
    pub(crate) fn folder(&self) -> Option<&Path> {
        let hosted = self.external || self.package.hosts_pages();
        self.package.dir().filter(|_| !hosted)
    }
}

/// The files of `package` whose change reloads `pane`'s page: those its `watch` names, else, for a
/// page wheeld serves from the folder, everything beside and below the page.
fn page_files(package: &Package, pane: &PluginPaneInfo) -> Vec<Stamp> {
    let Some(dir) = package.dir() else { return Vec::new() };
    let mut found = BTreeSet::new();
    let mut left = MODULE_ENTRIES;
    for pattern in &page_patterns(package, pane) {
        stamp_folder(dir, pattern_start(pattern), pattern, 0, &mut left, &mut found);
    }
    if left == 0 {
        tracing::warn!(package = %dir.display(), "a page watch covers more than {MODULE_ENTRIES} entries; a change to a file past them reloads nothing");
    }
    found.into_iter().collect()
}

/// The files `package`'s backend restarts for.
fn backend_files(package: &Package) -> Vec<Stamp> {
    let (Some(dir), Some(backend)) = (package.dir(), &package.info.backend) else { return Vec::new() };
    let mut found = BTreeSet::new();
    let mut left = MODULE_ENTRIES;
    for pattern in &backend.watch {
        stamp_folder(dir, pattern_start(pattern), pattern, 0, &mut left, &mut found);
    }
    found.into_iter().collect()
}

/// The patterns [`page_files`] matches; none for a script pane or a page its backend serves
/// with no `watch`.
pub(crate) fn page_patterns(package: &Package, pane: &PluginPaneInfo) -> Vec<String> {
    let Some(page) = &pane.page else { return Vec::new() };
    let beside = match Path::new(page).parent().and_then(Path::to_str) {
        Some("") | None => "*".to_string(),
        Some(parent) => format!("{parent}/*"),
    };
    let patterns = match (pane.watch.is_empty(), package.hosts_pages()) {
        (false, _) => pane.watch.clone(),
        (true, true) => return Vec::new(),
        (true, false) => vec![beside],
    };
    patterns.iter().map(|p| p.trim_start_matches("./").to_string()).collect()
}

/// The folder a page pattern starts in: all of it up to the last `/` before its first `*`.
pub(crate) fn pattern_start(pattern: &str) -> &str {
    let fixed = pattern.split('*').next().unwrap_or_default();
    fixed.rfind('/').map_or("", |i| &fixed[..i])
}

/// Folders a page's files are not looked for in below where a pattern starts.
pub(crate) fn page_skipped(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "node_modules" | "target")
}

/// Add each file below `rel` of `root` that `pattern` matches. [`page_skipped`] and linked
/// folders are not entered; `dist` and `build` hold what a page loads.
fn stamp_folder(root: &Path, rel: &str, pattern: &str, depth: usize, left: &mut usize, found: &mut BTreeSet<Stamp>) {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(root.join(rel)) else { return };
    for entry in entries.flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let name = entry.file_name();
        let (Some(name), Ok(kind)) = (name.to_str(), entry.file_type()) else { continue };
        let path = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
        if kind.is_dir() {
            if depth < MODULE_DEPTH && !page_skipped(name) {
                stamp_folder(root, &path, pattern, depth + 1, left, found);
            }
        } else if glob_match(pattern, &path) {
            if let Ok(meta) = std::fs::metadata(entry.path()) {
                found.insert((path, meta.len(), meta.modified().ok(), meta.ino()));
            }
        }
    }
}

/// The map type `AppState` keeps: pane id to the plugin pane it showed (plugin, pane) and what
/// clients last had for it.
pub(crate) type Seen = HashMap<String, ((String, String), Shown)>;

#[cfg(test)]
mod tests {
    /// A build writing under a package wakes no read; a saved script does.
    #[tokio::test]
    async fn a_build_writing_under_a_package_wakes_no_read_and_a_saved_script_does() {
        let root = std::env::temp_dir().join(format!("wheel-plugin-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (folder, package) = (root.join("plugins"), root.join("package"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&package).unwrap();
        let manifest = "[plugin]\nid = \"p\"\nversion = \"1\"\n[[pane]]\nid = \"a\"\ntitle = \"A\"\nscript = \"main.luau\"\n";
        std::fs::write(package.join(MANIFEST), manifest).unwrap();
        std::fs::write(package.join("main.luau"), "-- one").unwrap();
        std::os::unix::fs::symlink(&package, folder.join("p")).unwrap();
        let (folder, package) = (real_path(&folder), real_path(&package));
        let wanted = vec![folder.clone(), package.clone()];
        let interest = Arc::new(RwLock::new(Interest::read(vec![folder], wanted.clone())));
        let (_watchers, _wake, mut rx) = watch_targets_start(&watch_targets(&wanted), interest).unwrap();
        // The events of making the fixture can arrive after the watch starts.
        let second = std::time::Duration::from_secs(1);
        tokio::time::sleep(second).await;
        while rx.try_recv().is_ok() {}

        std::fs::write(root.join("unrelated"), "x").unwrap();
        assert!(tokio::time::timeout(second, rx.recv()).await.is_err(), "a write outside every package woke a read");

        for unread in ["target/debug/unit.o", "node_modules/dep/index.js", ".git/index", "backend.log"] {
            std::fs::create_dir_all(package.join(unread).parent().unwrap()).unwrap();
            std::fs::write(package.join(unread), "x").unwrap();
        }
        assert!(tokio::time::timeout(second, rx.recv()).await.is_err(), "a build's writes woke a read");

        std::fs::write(package.join("main.luau"), "-- two").unwrap();
        let mut changed = rx.recv().await.unwrap();
        for more in crate::fswatch::settle(&mut rx, second, 5 * second).await {
            changed.add(more);
        }
        assert!(!changed.all, "a saved script read everything");
        assert_eq!(changed.packages, BTreeSet::from([package]));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A package's link repointed, then a layout change before its event: the change's sync
    /// records the new link, so it has to send what it points to.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_package_repointed_just_before_a_sync_still_reaches_its_pane() {
        let base = crate::test_support::scratch();
        let dir = base.join("space");
        let plugins = project_plugins(dir.to_str().unwrap());
        let make = |folder: &Path, source: &str| {
            std::fs::create_dir_all(folder).unwrap();
            let manifest = "[plugin]\nid = \"p\"\nversion = \"1\"\n[[pane]]\nid = \"a\"\ntitle = \"A\"\nscript = \"main.luau\"\n";
            std::fs::write(folder.join(MANIFEST), manifest).unwrap();
            std::fs::write(folder.join("main.luau"), source).unwrap();
        };
        // Made and linked now, so that every one is watched and the repoint changes no watch.
        std::fs::create_dir_all(&plugins).unwrap();
        for round in 0..=5 {
            make(&base.join(format!("v{round}")), &format!("-- {round}"));
            std::os::unix::fs::symlink(base.join(format!("v{round}")), plugins.join(format!("z{round}"))).unwrap();
        }
        std::os::unix::fs::symlink(base.join("v0"), plugins.join("p")).unwrap();
        std::fs::write(dir.join("wheel.toml"), "").unwrap();
        let state = AppState::new("/dev/null".into(), "t".into(), base.join("inst"), "/bin/false".into());
        let space = state.space_create(Some(dir.to_str().unwrap().into()), None, None, None).unwrap();
        let wheel_proto::Node::Pane { id: pane, .. } = space.root else { panic!("a new space is one pane") };
        let shows = wheel_proto::PluginPaneRef { plugin: "p".into(), pane: "a".into() };
        state.pane_set_kind(&pane, wheel_proto::NewPaneKind::Plugin, None, None, None, Some(shows)).await.unwrap();
        state.sync_plugin_watch_now().await;
        let mut events = state.global.subscribe();
        for round in 1..=5 {
            // The watch's first read and the last round's events are done.
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            let new = base.join(format!("v{round}"));
            let source = format!("-- {round}");
            std::os::unix::fs::symlink(&new, base.join("next")).unwrap();
            std::fs::rename(base.join("next"), plugins.join("p")).unwrap();
            state.sync_plugin_watch_now().await;
            // The repointed package's script reaches the pane.
            let sent = async {
                loop {
                    if let ServerMsg::PluginSource { source: got, .. } = events.recv().await.unwrap() {
                        if got == source {
                            return;
                        }
                    }
                }
            };
            sent.await;
        }
    }

    #[test]
    fn a_manifests_icon_is_trimmed_and_a_blank_one_is_none() {
        let icon = |line: &str| parse_manifest(&format!("[plugin]\nid = \"demo\"\nversion = \"1\"\n{line}")).unwrap().icon;
        assert_eq!(icon("icon = \" rss \"").as_deref(), Some("rss"));
        assert_eq!(icon("icon = \"  \""), None);
        assert_eq!(icon(""), None);
    }

    use super::*;

    #[test]
    fn a_pane_names_a_page_or_a_script_and_only_a_page_is_watched() {
        let pane = |lines: &str| parse_manifest(&format!("[plugin]\nid = \"demo\"\nversion = \"1\"\n[[pane]]\nid = \"main\"\ntitle = \"Main\"\n{lines}")).map(|m| m.panes[0].clone());
        let page = pane("page = \"web/index.html\"\nwatch = [\"web/*\"]").unwrap();
        assert_eq!((page.page.as_deref(), page.script.as_str(), page.watch.len()), (Some("web/index.html"), "", 1));
        assert_eq!(pane("script = \"main.luau\"").unwrap().page, None);
        for bad in ["", "page = \"a.html\"\nscript = \"a.luau\"", "page = \"../a.html\"", "page = \"/a.html\"", "script = \"a.luau\"\nwatch = [\"*\"]", "page = \"a.html\"\nwatch = [\"../*\"]"] {
            assert!(pane(bad).is_err(), "{bad}");
        }
    }

    const GOOD: &str = r#"
[plugin]
id = "demo"
version = "1.2.3"

[backend]
command = "demo-server"

[[pane]]
id = "main"
title = "Demo"
script = "main.luau"
reads = ["a.b"]
actions = ["go"]
"#;

    fn write_plugin(root: &Path, folder: &str, manifest: &str) {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST), manifest).unwrap();
        std::fs::write(dir.join("main.luau"), "-- script").unwrap();
    }

    #[test]
    fn a_good_manifest_parses_and_a_backend_is_tolerated() {
        let m = parse_manifest(GOOD).unwrap();
        assert_eq!((m.id.as_str(), m.version.as_str()), ("demo", "1.2.3"));
        assert_eq!(m.panes.len(), 1);
        assert_eq!(m.panes[0].reads, ["a.b"]);
        assert_eq!(m.panes[0].actions, ["go"]);
        let m = parse_manifest(
            "[plugin]\nid=\"x\"\nversion=\"1\"\n[[pane]]\nid=\"p\"\ntitle=\"P\"\nscript=\"s.luau\"\n",
        )
        .unwrap();
        assert!(m.panes[0].reads.is_empty() && m.panes[0].actions.is_empty());
        assert!(m.backend.is_none());
    }

    #[test]
    fn a_backend_connect_is_one_absolute_unix_socket_or_refused_with_why() {
        let manifest = |c: &str| {
            format!("[plugin]\nid=\"x\"\nversion=\"1\"\n[backend]\ncommand=\"run\"\nconnect=\"{c}\"\n")
        };
        let ok = parse_manifest(&manifest("unix:///run/x.sock")).unwrap().backend.unwrap();
        assert_eq!(ok.attach.as_deref(), Some("unix:///run/x.sock"));
        for (bad, why) in [
            ("unix://rel.sock", "absolute path"),
            ("ws://h:1/", "not a unix socket"),
            ("http://h/", "neither"),
            ("", "no connect"),
        ] {
            let err = parse_manifest(&manifest(bad)).unwrap_err();
            assert!(err.contains("[backend]") && err.contains(why), "{bad}: {err}");
        }
        let none = parse_manifest("[plugin]\nid=\"x\"\nversion=\"1\"\n[backend]\ncommand=\"run\"\n");
        assert_eq!(none.unwrap().backend.unwrap().attach, None);
    }

    #[test]
    fn a_backend_table_parses_with_its_defaults() {
        let backend = parse_manifest(GOOD).unwrap().backend.unwrap();
        assert_eq!(backend.command, "demo-server");
        assert_eq!(backend.transport, BackendTransport::Stdio);
        assert_eq!(backend.restart, "on-failure");
        assert_eq!(backend.state, BackendState::Stopped);
        assert!(backend.watch.is_empty() && backend.needs.is_empty() && backend.pid.is_none());
        let full = "[plugin]\nid=\"x\"\nversion=\"1\"\n[backend]\ncommand=\"run it\"\ntransport=\"unix\"\nrestart=\"never\"\nwatch=[\"src\"]\nneeds=[\"net\"]\n";
        let backend = parse_manifest(full).unwrap().backend.unwrap();
        assert_eq!(backend.transport, BackendTransport::Unix);
        assert_eq!(backend.restart, "never");
        assert_eq!(backend.watch, ["src"]);
        assert_eq!(backend.needs, ["net"]);
    }

    #[test]
    fn a_bad_backend_table_is_refused() {
        let head = "[plugin]\nid=\"x\"\nversion=\"1\"\n[backend]\n";
        for bad in [
            "command=\"\"\n",
            "transport=\"stdio\"\n",
            "command=\"a\"\ntransport=\"tcp\"\n",
            "command=\"a\"\nrestart=\"sometimes\"\n",
        ] {
            assert!(parse_manifest(&format!("{head}{bad}")).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_commands_table_gives_the_command_backend() {
        let head = "[plugin]\nid=\"x\"\nversion=\"1\"\n";
        let m = parse_manifest(&format!("{head}[commands.feeds.now]\nrun=\"date +%s\"\nevery=1\n")).unwrap();
        let b = m.backend.unwrap();
        assert_eq!((b.command.as_str(), b.watch.as_slice()), ("wheel-commands", &[MANIFEST.to_string()][..]));
        let e = parse_manifest(&format!("{head}[commands.feeds.now]\nrun=\"x\"\nevry=1\n")).unwrap_err();
        assert!(e.contains("evry"), "{e}");
        let e = parse_manifest(&format!("{head}[backend]\ncommand=\"a\"\n[commands.actions.go]\nrun=\"x\"\n")).unwrap_err();
        assert!(e.contains("not both"), "{e}");
    }

    #[test]
    fn a_bad_manifest_is_refused() {
        assert!(parse_manifest("not toml [").is_err());
        assert!(parse_manifest("[plugin]\nid=\"x\"\n").is_err(), "no version");
        assert!(parse_manifest("[plugin]\nid=\"a/b\"\nversion=\"1\"\n").is_err());
    }

    #[test]
    fn agent_actions_are_read_and_checked() {
        let base = "[plugin]\nid=\"x\"\nversion=\"1\"\n[backend]\ncommand=\"b\"\n";
        let m = parse_manifest(&format!("{base}[agent]\nactions=[\"post\"]\n")).unwrap();
        assert_eq!(m.agent_actions, vec!["post".to_string()]);
        assert!(parse_manifest(base).unwrap().agent_actions.is_empty());
        let dotted = parse_manifest(&format!("{base}[agent]\nactions=[\"x.post\"]\n")).unwrap_err();
        assert!(dotted.contains("not one action name"), "{dotted}");
        assert!(parse_manifest(&format!("{base}[agent]\nactoins=[\"post\"]\n")).is_err(), "unknown key");
        let no_backend = parse_manifest("[plugin]\nid=\"x\"\nversion=\"1\"\n[agent]\nactions=[\"post\"]\n").unwrap_err();
        assert!(no_backend.contains("need a [backend]"), "{no_backend}");
    }

    #[test]
    fn a_script_path_that_escapes_the_package_is_refused() {
        for script in ["/etc/passwd", "../x.luau", "a/../../x.luau", ""] {
            let text = format!(
                "[plugin]\nid=\"x\"\nversion=\"1\"\n[[pane]]\nid=\"p\"\ntitle=\"P\"\nscript=\"{script}\"\n"
            );
            assert!(parse_manifest(&text).is_err(), "{script:?}");
        }
        let ok = "[plugin]\nid=\"x\"\nversion=\"1\"\n[[pane]]\nid=\"p\"\ntitle=\"P\"\nscript=\"ui/main.luau\"\n";
        assert!(parse_manifest(ok).is_ok());
    }

    #[test]
    fn a_pane_description_is_read_and_a_blank_one_is_none() {
        let head = "[plugin]\nid=\"x\"\nversion=\"1\"\n";
        let pane = |extra: &str| format!("{head}[[pane]]\nid=\"p\"\ntitle=\"P\"\nscript=\"p.luau\"\n{extra}");
        let m = parse_manifest(&pane("description=\" Shows a picture. \"\n")).unwrap();
        assert_eq!(m.panes[0].description.as_deref(), Some("Shows a picture."));
        assert_eq!(parse_manifest(&pane("description=\" \"\n")).unwrap().panes[0].description, None);
        assert_eq!(parse_manifest(&pane("")).unwrap().panes[0].description, None);
    }

    #[test]
    fn a_bad_package_lists_with_an_error_and_no_panes() {
        let machine = crate::test_support::scratch();
        write_plugin(&machine, "broken", "[plugin\n");
        let all = discover(None, &machine);
        let broken = all.iter().find(|p| p.info.id == "broken").unwrap();
        assert!(broken.info.error.is_some() && broken.info.panes.is_empty());
        assert!(resolve(&all, "broken").is_err());
    }

    #[test]
    fn an_id_resolves_project_then_machine_then_builtin() {
        let root = crate::test_support::scratch();
        let (space, machine) = (root.join("space"), root.join("machine"));
        write_plugin(&project_plugins(space.to_str().unwrap()), "sample", &GOOD.replace("demo", "sample"));
        write_plugin(&machine, "sample", &GOOD.replace("demo", "sample").replace("1.2.3", "9.9.9"));
        write_plugin(&machine, "demo", GOOD);
        let all = discover(space.to_str(), &machine);
        let scopes: Vec<_> = all.iter().map(|p| (p.info.id.as_str(), p.info.scope)).collect();
        assert_eq!(
            scopes,
            [
                ("sample", PluginScope::Project),
                ("demo", PluginScope::Machine),
                ("sample", PluginScope::Machine),
                ("sample", PluginScope::Builtin),
            ]
        );
        assert_eq!(resolve(&all, "sample").unwrap().info.scope, PluginScope::Project);
        let pane = find_pane(resolve(&all, "demo").unwrap(), "main").unwrap();
        assert_eq!(read_script(resolve(&all, "demo").unwrap(), pane).unwrap().0.source, "-- script");
        assert!(find_pane(resolve(&all, "demo").unwrap(), "nope").is_err());
        assert!(resolve(&all, "ghost").is_err());
    }

    const VIEW: &str = "[plugin]\nid = \"board\"\nversion = \"1\"\n\n[[view]]\nid = \"main\"\ntitle = \"Board\"\nicon = \"square.grid.3x3\"\nscript = \"main.luau\"\nreads = [\"board.*\"]\nactions = [\"board.move\"]\nbadge = \"board.waiting\"\n";

    #[test]
    fn a_view_parses_with_its_fields() {
        let m = parse_manifest(VIEW).unwrap();
        assert!(m.panes.is_empty());
        assert_eq!(
            m.views,
            [PluginViewInfo {
                id: "main".into(),
                title: "Board".into(),
                icon: "square.grid.3x3".into(),
                script: "main.luau".into(),
                reads: vec!["board.*".into()],
                actions: vec!["board.move".into()],
                badge: Some("board.waiting".into()),
            }]
        );
        let bare = "[plugin]\nid=\"x\"\nversion=\"1\"\n[[view]]\nid=\"v\"\ntitle=\"V\"\nicon=\"eye\"\nscript=\"v.luau\"\n";
        let v = &parse_manifest(bare).unwrap().views[0];
        assert!(v.reads.is_empty() && v.actions.is_empty() && v.badge.is_none());
    }

    #[test]
    fn a_bad_view_is_refused() {
        let head = "[plugin]\nid=\"x\"\nversion=\"1\"\n";
        let view = |body: &str| format!("{head}[[view]]\n{body}\n");
        let ok = "id=\"v\"\ntitle=\"V\"\nicon=\"eye\"\nscript=\"v.luau\"";
        for (bad, says) in [
            (view(&ok.replace("id=\"v\"", "id=\"a/b\"")), "not one plain name"),
            (format!("{}{}", view(ok), view(ok).trim_start_matches(head)), "appears twice"),
            (view(&ok.replace("icon=\"eye\"", "icon=\" \"")), "needs a title and an icon"),
            (view(&ok.replace("title=\"V\"", "title=\"\"")), "needs a title and an icon"),
            (view(&ok.replace("v.luau", "../v.luau")), "inside the package"),
            (view(&format!("{ok}\nreads=[\"x.a\"]\nbadge=\"x.b\"")), "is not a feed its reads match"),
            (view("id=\"v\"\ntitle=\"V\"\nscript=\"v.luau\""), "icon"),
        ] {
            let err = parse_manifest(&bad).unwrap_err();
            assert!(err.contains(says), "{bad}: {err}");
        }
        // A view id may repeat a pane id: they are looked up apart.
        let both = format!("{head}[[pane]]\nid=\"v\"\ntitle=\"P\"\nscript=\"p.luau\"\n[[view]]\n{ok}\n");
        assert!(parse_manifest(&both).is_ok());
    }

    #[test]
    fn a_space_lists_the_views_of_the_package_each_id_resolves_to() {
        let root = crate::test_support::scratch();
        let (space, machine) = (root.join("space"), root.join("machine"));
        let project = project_plugins(space.to_str().unwrap());
        write_plugin(&project, "board", &VIEW.replace("Board", "Project board"));
        write_plugin(&machine, "board", VIEW);
        write_plugin(&machine, "radar", &VIEW.replace("board", "radar").replace("\"main\"", "\"scan\""));
        // A broken package hides the machine's package of the same id, and lists nothing.
        write_plugin(&project, "radio", "[plugin]\nid = \"radio\"\n");
        write_plugin(&machine, "radio", &VIEW.replace("board", "radio"));
        let packages = discover(space.to_str(), &machine);
        let views = views_of("s1", &packages);
        let listed: Vec<_> = views.iter().map(|v| (v.plugin.as_str(), v.id.as_str(), v.title.as_str(), v.scope)).collect();
        assert_eq!(listed, [("board", "main", "Project board", PluginScope::Project), ("radar", "scan", "Board", PluginScope::Machine)]);
        assert_eq!(views[0].address, "view:s1/board/main");
        assert_eq!(views[0].badge.as_deref(), Some("board.waiting"));
        // A space with no project package of that id gets the machine's.
        let other = views_of("s2", &discover(root.join("elsewhere").to_str(), &machine));
        assert_eq!(other.iter().map(|v| v.title.as_str()).collect::<Vec<_>>(), ["Board", "Board", "Board"]);

        // Its entry reads as a pane entry, and its script reads as a pane's.
        let board = resolve(&packages, "board").unwrap();
        let entry = find_entry(board, true, "main").unwrap();
        assert_eq!((entry.reads.as_slice(), entry.actions.as_slice()), (&["board.*".to_string()][..], &["board.move".to_string()][..]));
        assert_eq!(read_script(board, &entry).unwrap().0.chunk, "board/main.luau");
        assert!(find_entry(board, false, "main").is_err(), "a view is not a pane");
        assert!(find_entry(board, true, "nope").is_err());
    }

    #[test]
    fn a_project_plugin_lists_only_for_its_own_space() {
        let root = crate::test_support::scratch();
        let (a, b, machine) = (root.join("a"), root.join("b"), root.join("machine"));
        write_plugin(&project_plugins(a.to_str().unwrap()), "demo", GOOD);
        std::fs::create_dir_all(&b).unwrap();
        let in_a = discover(a.to_str(), &machine);
        let in_b = discover(b.to_str(), &machine);
        assert!(in_a.iter().any(|p| p.info.id == "demo"));
        assert!(!in_b.iter().any(|p| p.info.id == "demo"));
        assert!(in_b.iter().any(|p| p.info.id == "sample"), "built-ins are everywhere");
    }

    #[test]
    fn a_project_folder_that_is_the_machines_lists_its_packages_once() {
        let root = crate::test_support::scratch();
        let (home, child) = (root.join("home"), root.join("home/project"));
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(home.join("wheel.toml"), "").unwrap();
        let machine = home.join(".wheel/plugins");
        write_plugin(&machine, "demo", GOOD);
        std::os::unix::fs::symlink(&home, root.join("linked")).unwrap();
        for (dir, machine) in [(child.clone(), machine.clone()), (home.clone(), machine.clone()), (child, root.join("linked/.wheel/plugins"))] {
            let demos: Vec<PluginScope> = discover(dir.to_str(), &machine).iter().filter(|p| p.info.id == "demo").map(|p| p.info.scope).collect();
            assert_eq!(demos, [PluginScope::Machine], "{}", dir.display());
        }
    }

    #[test]
    fn the_sample_builtin_reads_its_embedded_script() {
        let all = discover(None, Path::new("/nonexistent"));
        let sample = resolve(&all, "sample").unwrap();
        let pane = find_pane(sample, "counter").unwrap();
        let script = read_script(sample, pane).unwrap().0;
        assert_eq!(script.chunk, "sample/main.luau");
        assert!(!script.source.is_empty());
    }

    #[test]
    fn a_script_reads_its_panes_own_folder_not_the_project_above_it() {
        let tmp = tempfile::tempdir().unwrap();
        let below = tmp.path().join("sub");
        std::fs::create_dir_all(&below).unwrap();
        std::fs::write(tmp.path().join("wheel.toml"), "").unwrap();
        let below = below.display().to_string();
        let spaces: Spaces = serde_json::from_value(serde_json::json!({"spaces": [{"id": "s1", "name": "n", "root":
            {"node": "pane", "id": "p1", "cwd": below, "kind": "plugin", "plugin": "g", "pane": "e"}}]}))
        .unwrap();
        let host = script_host(&spaces, "p1").unwrap();
        assert_eq!(host.context("p1")["cwd"], below.as_str());
        assert_ne!(host.cwd, below, "the plugin still resolves in the project");
    }

    #[test]
    fn a_row_address_of_an_unknown_space_is_refused() {
        let err = script_host(&Spaces::default(), &wheel_proto::row_address("nope", "usage", "strip")).unwrap_err();
        assert_eq!(err, "no space nope");
    }

    #[test]
    fn only_a_plugin_pane_shows_a_plugin() {
        let kind = |json: &str| serde_json::from_str::<PaneKind>(json).unwrap();
        let plugin = kind(r#"{"kind":"plugin","plugin":"demo","pane":"main"}"#);
        assert_eq!(shown_plugin(&plugin), Some(("demo".to_string(), "main".to_string())));
        assert_eq!(shown_plugin(&kind(r#"{"kind":"agent","agent":"claude-1","harness":"claude"}"#)), None);
        assert_eq!(shown_plugin(&kind(r#"{"kind":"terminal","term":"t1"}"#)), None);
    }

    #[test]
    fn a_terminal_counts_as_an_agent_only_while_one_runs_in_it() {
        let kind = |json: &str| serde_json::from_str::<PaneKind>(json).unwrap();
        let running = kind(r#"{"kind":"terminal","term":"t1","agent":{"name":"claude-code","conversation":"c1"}}"#);
        assert_eq!(terminal_runs_agent(&running), Some(true));
        assert_eq!(terminal_runs_agent(&kind(r#"{"kind":"terminal","term":"t1"}"#)), Some(false));
        assert_eq!(terminal_runs_agent(&kind(r#"{"kind":"agent","agent":"claude-1","harness":"claude"}"#)), None);
    }

    #[test]
    fn a_symlinked_script_out_of_the_package_is_not_read() {
        let root = crate::test_support::scratch();
        let machine = root.join("machine");
        write_plugin(&machine, "demo", GOOD);
        std::fs::write(root.join("secret"), "secret").unwrap();
        let script = machine.join("demo/main.luau");
        std::fs::remove_file(&script).unwrap();
        std::os::unix::fs::symlink(root.join("secret"), &script).unwrap();
        let all = discover(None, &machine);
        let demo = resolve(&all, "demo").unwrap();
        assert!(read_script(demo, find_pane(demo, "main").unwrap()).is_err());
    }

    #[test]
    fn a_script_over_one_megabyte_is_refused() {
        let root = crate::test_support::scratch();
        let machine = root.join("machine");
        write_plugin(&machine, "demo", GOOD);
        let script = machine.join("demo/main.luau");
        std::fs::write(&script, vec![b'-'; MAX_SCRIPT as usize]).unwrap();
        let all = discover(None, &machine);
        let demo = resolve(&all, "demo").unwrap();
        let pane = find_pane(demo, "main").unwrap();
        assert_eq!(read_script(demo, pane).unwrap().0.source.len() as u64, MAX_SCRIPT);
        std::fs::write(&script, vec![b'-'; MAX_SCRIPT as usize + 1]).unwrap();
        let err = read_script(demo, pane).unwrap_err();
        assert!(err.contains("larger than 1 MB"), "{err}");
    }

    #[test]
    fn the_packages_other_luau_files_come_with_the_script() {
        let root = crate::test_support::scratch();
        let machine = root.join("machine");
        write_plugin(&machine, "demo", GOOD);
        let dir = machine.join("demo");
        std::fs::create_dir_all(dir.join("lib/deep")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("lib/ui.luau"), "return 1").unwrap();
        std::fs::write(dir.join("lib/deep/x.luau"), "return 2").unwrap();
        std::fs::write(dir.join("lib/notes.md"), "no").unwrap();
        std::fs::write(dir.join(".git/hidden.luau"), "no").unwrap();
        std::fs::write(dir.join("node_modules/dep.luau"), "no").unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/built.luau"), "no").unwrap();
        // Not UTF-8: left out, never a refusal of the pane.
        std::fs::write(dir.join("lib/latin1.luau"), [0xff, 0xfe, 0x00]).unwrap();
        std::fs::write(root.join("outside.luau"), "secret").unwrap();
        std::os::unix::fs::symlink(root.join("outside.luau"), dir.join("lib/leak.luau")).unwrap();
        let all = discover(None, &machine);
        let demo = resolve(&all, "demo").unwrap();
        let script = read_script(demo, find_pane(demo, "main").unwrap()).unwrap().0;
        assert_eq!(script.source, "-- script");
        let keys: Vec<&str> = script.modules.keys().map(String::as_str).collect();
        assert_eq!(keys, ["lib/deep/x.luau", "lib/ui.luau"]);
        assert_eq!(script.modules["lib/ui.luau"], "return 1");
    }

    #[test]
    fn a_package_folder_that_is_a_symlink_is_found_and_its_modules_come_with_it() {
        let root = crate::test_support::scratch();
        let machine = root.join("machine");
        write_plugin(&root, "repo-package", GOOD);
        std::fs::create_dir_all(root.join("repo-package/lib")).unwrap();
        std::fs::write(root.join("repo-package/lib/ui.luau"), "return 1").unwrap();
        std::fs::create_dir_all(&machine).unwrap();
        std::os::unix::fs::symlink(root.join("repo-package"), machine.join("demo")).unwrap();
        let all = discover(None, &machine);
        let demo = resolve(&all, "demo").unwrap();
        let script = read_script(demo, find_pane(demo, "main").unwrap()).unwrap().0;
        assert_eq!(script.source, "-- script");
        let keys: Vec<&str> = script.modules.keys().map(String::as_str).collect();
        assert_eq!(keys, ["lib/ui.luau"]);
    }

    #[test]
    fn a_script_just_written_is_unsettled_and_an_old_one_is_settled() {
        let root = crate::test_support::scratch();
        let machine = root.join("machine");
        write_plugin(&machine, "demo", GOOD);
        let all = discover(None, &machine);
        let demo = resolve(&all, "demo").unwrap();
        let unsettled = || read_script(demo, find_pane(demo, "main").unwrap()).unwrap().1;
        let now = std::time::SystemTime::now();
        let age = |name: &str, at| {
            std::fs::File::options().write(true).open(machine.join("demo").join(name)).unwrap().set_modified(at).unwrap()
        };
        let hour = std::time::Duration::from_secs(3600);
        std::fs::write(machine.join("demo/ui.luau"), "return 1").unwrap();
        // "Now" is taken as each time is set, so a slow machine cannot age it before the read.
        for (script, module, expect) in [(true, false, true), (false, true, true), (false, false, false)] {
            age("main.luau", if script { std::time::SystemTime::now() } else { now - hour });
            age("ui.luau", if module { std::time::SystemTime::now() } else { now - hour });
            assert_eq!(unsettled(), expect, "script {script}, module {module}");
        }
        age("main.luau", now + hour);
        assert!(!unsettled(), "a time in the future");
    }

    #[test]
    fn modules_count_against_the_one_megabyte_budget() {
        let root = crate::test_support::scratch();
        let machine = root.join("machine");
        write_plugin(&machine, "demo", GOOD);
        let half = MAX_SCRIPT as usize / 2;
        std::fs::write(machine.join("demo/a.luau"), vec![b'-'; half]).unwrap();
        std::fs::write(machine.join("demo/b.luau"), vec![b'-'; half]).unwrap();
        let all = discover(None, &machine);
        let demo = resolve(&all, "demo").unwrap();
        let err = read_script(demo, find_pane(demo, "main").unwrap()).unwrap_err();
        assert!(err.contains("larger than 1 MB"), "{err}");
    }

    #[test]
    fn a_star_matches_any_run_of_characters_and_nothing_else_is_special() {
        assert!(glob_match("clock.now", "clock.now"));
        assert!(!glob_match("clock.now", "clock.nowx"));
        assert!(!glob_match("clock.now", "clock.no"));
        assert!(glob_match("clock.*", "clock.now"));
        assert!(glob_match("clock.*", "clock."));
        assert!(glob_match("*", "a.b.c"));
        assert!(glob_match("*", ""));
        assert!(glob_match("a*c", "abbbc"));
        assert!(glob_match("a*c", "ac"));
        assert!(!glob_match("a*c", "ab"));
        assert!(!glob_match("a*c", "cab"));
        assert!(glob_match("*.now", "clock.now"));
        assert!(!glob_match("*.now", "clock.nowhere"));
        assert!(glob_match("a*b*c", "a1b2c"));
        assert!(!glob_match("a*b*c", "a1c2b"));
        assert!(glob_match("a**c", "ac"));
        assert!(!glob_match("clock.*", "wheel.spaces"));
        assert!(glob_match("a?.[x]", "a?.[x]") && !glob_match("a?.[x]", "ab.x"));
        assert!(!glob_match("ab*ba", "aba"), "prefix and suffix may not overlap");
    }
}
