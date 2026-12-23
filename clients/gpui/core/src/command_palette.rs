//! The command palette over the window: one search field over the verbs, the open spaces and
//! panes, the artifacts, the recent directories and the actions. A port of
//! apple/WheelKit/Sources/WheelKit/CommandPalette.swift's verb list (the desktop's) and New Space
//! mode: pure state, so the view draws it and a check reads it back as one.
use crate::pane_search::{self, Field, Subject};
use std::collections::HashMap;
use wheel_proto::{ArtifactInfo, ArtifactScope, DirEntry, RecentDir};

/// One action the palette offers: the registry's id and title, with the key the keymap gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteAction {
    pub id: String,
    pub title: String,
    pub shortcut: String,
}
pub const OPEN_FOLDER_ID: &str = "open-folder";

/// A thing to do, named before what it is done to. The root list is these; choosing one lists
/// what it can act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    SwitchSpace,
    CloseSpace,
    GoToPane,
    ClosePane,
    NewPane,
    ChangePaneType,
    ShowArtifact,
}
impl Verb {
    pub const ALL: [Verb; 7] = [Verb::SwitchSpace, Verb::CloseSpace, Verb::GoToPane, Verb::ClosePane, Verb::NewPane, Verb::ChangePaneType, Verb::ShowArtifact];
    pub fn name(self) -> &'static str {
        match self {
            Verb::SwitchSpace => "switchSpace",
            Verb::CloseSpace => "closeSpace",
            Verb::GoToPane => "goToPane",
            Verb::ClosePane => "closePane",
            Verb::NewPane => "newPane",
            Verb::ChangePaneType => "changePaneType",
            Verb::ShowArtifact => "showArtifact",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Verb::SwitchSpace => "Switch to Space…",
            Verb::CloseSpace => "Close Space…",
            Verb::GoToPane => "Go to Pane…",
            Verb::ClosePane => "Close Pane…",
            Verb::NewPane => "New Pane…",
            Verb::ChangePaneType => "Change Pane Type…",
            Verb::ShowArtifact => "Show Artifact…",
        }
    }
    /// The search field's hint once the verb is chosen.
    pub fn prompt(self) -> String {
        format!("{} — pick one", self.title().trim_end_matches('…'))
    }
    /// Whether an action belongs to this verb's list rather than the root's own.
    fn claims(self, id: &str) -> bool {
        match self {
            Verb::NewPane => id == "split-right" || id == "split-down",
            Verb::ChangePaneType => id.starts_with("pane-") || id == "switch-view",
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Commands,
    Spaces,
    Panes,
    Artifacts,
    Folders,
}
impl Category {
    const ALL: [Self; 5] = [Self::Commands, Self::Spaces, Self::Panes, Self::Artifacts, Self::Folders];

    pub fn name(self) -> &'static str {
        match self {
            Self::Commands => "Commands",
            Self::Spaces => "Spaces",
            Self::Panes => "Panes",
            Self::Artifacts => "Artifacts",
            Self::Folders => "Folders",
        }
    }
    pub fn prefix(self) -> String {
        format!("{}: ", self.name().to_ascii_lowercase())
    }
    fn split(query: &str) -> Option<(Self, &str)> {
        let (name, text) = query.trim_start().split_once(':')?;
        Self::ALL.into_iter().find(|cat| cat.name().eq_ignore_ascii_case(name))
            .map(|cat| (cat, text.trim_start()))
    }
    fn includes(self, item: &Item) -> bool {
        match self {
            Self::Commands => matches!(item, Item::Action { .. } | Item::Verb(_) | Item::Target { .. } | Item::NewSpaceMode | Item::OpenFolder),
            Self::Spaces => matches!(item, Item::Space { .. }),
            Self::Panes => matches!(item, Item::Pane { .. }),
            Self::Artifacts => matches!(item, Item::Artifact { .. }),
            Self::Folders => matches!(item, Item::Folder { .. } | Item::Recent { .. }),
        }
    }
}

/// What a palette row runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Category(Category),
    Action { id: String, title: String, shortcut: String },
    /// A space that is open now.
    Space { id: String, name: String },
    /// A verb row: choosing it lists what it can act on.
    Verb(Verb),
    /// A close verb's target: `id` is the space or pane it closes.
    Target { verb: Verb, id: String, title: String, detail: String },
    /// Make another space in the folder of one that is open now; `name` is that space's.
    /// A pane of an open space; `space` is the id of the space holding it.
    Pane { id: String, space: String, name: String, space_name: String, session_name: String, here: bool, order: usize },
    /// An artifact a web pane can show, opened in a new pane split right of the focused one.
    Artifact { scope: ArtifactScope, name: String, title: String },
    /// A directory a space was made for and is not open now.
    Recent { dir: String },
    /// Switch the palette to New Space mode.
    NewSpaceMode,
    /// A folder New Space mode lists; `space` is the id of the space already open there.
    Folder { path: String },
    /// New Space mode's note that the host could not list the typed folder.
    Missing { path: String, error: String },
    /// Open the folder picker from the command palette.
    OpenFolder,
    /// Move mode: move the pane to the end of space `id`, which session `session` holds.
    MoveTo { id: String, name: String, session: String },
    /// Move mode: move the pane into a new space of its own.
    MoveNewSpace,
}
impl Item {
    pub fn id(&self) -> String {
        match self {
            Item::Category(cat) => format!("category:{}", cat.name().to_ascii_lowercase()),
            Item::Action { id, .. } => format!("action:{id}"),
            Item::Space { id, .. } => format!("space:{id}"),
            Item::Verb(verb) => format!("verb:{}", verb.name()),
            Item::Target { verb, id, .. } => format!("target:{}/{id}", verb.name()),
            Item::Pane { id, .. } => format!("pane:{id}"),
            Item::Artifact { scope, name, .. } => format!("artifact:{}/{name}", crate::pane_picker::scope_name(*scope)),
            Item::Recent { dir } => format!("recent:{dir}"),
            Item::NewSpaceMode => "action:new-space".into(),
            Item::Folder { path, .. } => format!("folder:{path}"),
            Item::Missing { path, .. } => format!("missing:{path}"),
            Item::OpenFolder => format!("action:{OPEN_FOLDER_ID}"),
            Item::MoveTo { id, .. } => format!("move:{id}"),
            Item::MoveNewSpace => "move:new-space".into(),
        }
    }
    /// What the log and a check call the row's kind.
    pub fn kind(&self) -> &'static str {
        match self {
            Item::Category(_) => "category",
            Item::Action { .. } => "action",
            Item::Space { .. } => "space",
            Item::Verb(_) => "verb",
            Item::Target { .. } => "target",
            Item::Pane { .. } => "pane",
            Item::Artifact { .. } => "artifact",
            Item::Recent { .. } => "recent",
            Item::NewSpaceMode => "new_space_mode",
            Item::Folder { .. } => "folder",
            Item::Missing { .. } => "missing",
            Item::OpenFolder => "open_folder",
            Item::MoveTo { .. } => "move_to",
            Item::MoveNewSpace => "move_new_space",
        }
    }
    pub fn title(&self) -> String {
        match self {
            Item::Category(cat) => cat.name().into(),
            Item::Action { title, .. } => title.clone(),
            Item::Space { name, .. } => format!("Switch to {name}"),
            Item::Verb(verb) => verb.title().to_owned(),
            Item::Target { title, .. } => title.clone(),
            Item::Pane { name, .. } => name.clone(),
            Item::Artifact { name, title, .. } => if title.is_empty() { name.clone() } else { title.clone() },
            Item::Recent { dir } => format!("New Space in {}", last_component(dir)),
            Item::NewSpaceMode => "New Space…".into(),
            Item::Folder { path, .. } => last_component(path).to_owned(),
            Item::Missing { error, .. } => error.clone(),
            Item::OpenFolder => "Open Folder…".into(),
            Item::MoveTo { name, .. } => name.clone(),
            Item::MoveNewSpace => "New Space".into(),
        }
    }
    /// The second line of the row: the shortcut or the path.
    pub fn detail(&self) -> String {
        match self {
            Item::Category(_) => "↵ Narrow".into(),
            Item::Action { shortcut, .. } => shortcut.clone(),
            Item::Space { .. } => String::new(),
            Item::Target { detail, .. } => detail.clone(),
            Item::Pane { space_name, session_name, .. } => format!("{space_name} - {session_name}"),
            Item::Artifact { scope, name, .. } => format!("{} · {name}", crate::pane_picker::scope_name(*scope)),
            Item::Recent { dir } => dir.clone(),
            Item::Folder { path } => path.clone(),
            Item::Verb(_) | Item::NewSpaceMode | Item::Missing { .. } | Item::OpenFolder | Item::MoveTo { .. } | Item::MoveNewSpace => String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub item: Item,
    pub score: i32,
}
impl Row {
    pub fn id(&self) -> String {
        self.item.id()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpenSpace {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct OpenPane {
    pub id: String,
    pub space: String,
    pub space_name: String,
    pub session_name: String,
    /// The pane is in the space the palette was opened from.
    pub here: bool,
    /// Where its space sits in the sidebar (`pane_search::Subject::order`).
    pub order: usize,
    pub name: String,
}

/// What the palette searches: everything (`root`), folders to make a space for (`new_space`), or
/// the spaces a pane can move to (`move_pane`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Root,
    NewSpace,
    MovePane,
}
impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Root => "root",
            Mode::NewSpace => "new_space",
            Mode::MovePane => "move_pane",
        }
    }
}

/// A space a pane can move to, with the name of the session holding it.
#[derive(Clone, Debug, PartialEq)]
pub struct MoveSpace {
    pub id: String,
    pub name: String,
    pub session: String,
}

/// What one `dir_list` answered for a folder: its subfolders, or why it has none.
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub path: String,
    pub dirs: Vec<DirEntry>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandPalette {
    pub mode: Mode,
    /// The verb whose targets the list shows, or None for the root list.
    pub verb: Option<Verb>,
    pub query: String,
    /// The folder picked becomes an existing pane's, so a recent folder's row names no new space.
    pub for_pane: bool,
    /// Index into `rows`; 0 when there are none.
    pub selected: usize,
    pub rows: Vec<Row>,
    revealed: bool,
    /// The window shows this Mac's wheeld, so the Finder panel picks a folder it can open.
    pub finder: bool,
    spaces: Vec<OpenSpace>,
    panes: Vec<OpenPane>,
    artifacts: Vec<ArtifactInfo>,
    recents: Vec<RecentDir>,
    actions: Vec<PaletteAction>,
    roots: Vec<String>,
    listings: HashMap<String, Listing>,
    /// Move mode's pane, as (id, name).
    moving: Option<(String, String)>,
    move_spaces: Vec<MoveSpace>,
}

impl CommandPalette {
    pub fn new(mode: Mode) -> Self {
        Self { mode, verb: None, query: String::new(), for_pane: false, selected: 0, rows: vec![], revealed: false, finder: true, spaces: vec![], panes: vec![], artifacts: vec![], recents: vec![], actions: vec![], roots: vec![], listings: HashMap::new(), moving: None, move_spaces: vec![] }
    }
    /// The palette in move mode for pane `pane`, called `name`.
    pub fn moving(pane: &str, name: &str) -> Self {
        Self { moving: Some((pane.to_owned(), name.to_owned())), ..Self::new(Mode::MovePane) }
    }
    /// Move mode's pane, as (id, name).
    pub fn moving_pane(&self) -> Option<(&str, &str)> {
        self.moving.as_ref().filter(|_| self.mode == Mode::MovePane).map(|(id, name)| (id.as_str(), name.as_str()))
    }
    /// The spaces move mode offers, in their sessions' order; the query stays.
    pub fn list_moves(&mut self, spaces: Vec<MoveSpace>) {
        self.move_spaces = spaces;
        self.refilter();
    }
    /// The session name drawn above visible row `index` in move mode: where a session's run of
    /// spaces starts.
    pub fn heading(&self, index: usize) -> Option<&str> {
        let rows = self.visible_rows();
        let Item::MoveTo { session, .. } = &rows.get(index)?.item else { return None };
        let before = index.checked_sub(1).and_then(|i| match &rows[i].item {
            Item::MoveTo { session, .. } => Some(session.as_str()),
            _ => None,
        });
        (before != Some(session.as_str())).then_some(session.as_str())
    }
    /// Whether Esc or Backspace on an empty field steps back instead of closing.
    pub fn is_staged(&self) -> bool {
        if self.mode == Mode::MovePane {
            return !self.query.is_empty();
        }
        self.mode == Mode::NewSpace || self.verb.is_some() || !self.query.is_empty() || self.revealed
    }
    /// The search field's hint.
    pub fn placeholder(&self) -> String {
        match (self.mode, self.verb) {
            (Mode::NewSpace, _) => "Folder name or path".into(),
            (Mode::MovePane, _) => "Space or session".into(),
            (_, Some(verb)) => verb.prompt(),
            _ => "Search Wheel…".into(),
        }
    }
    /// Choose a verb: the list becomes its targets, with an empty field.
    pub fn enter(&mut self, verb: Verb) {
        self.verb = Some(verb);
        self.query.clear();
        self.refilter();
    }
    /// Step back to the root list.
    pub fn leave_stage(&mut self) {
        if self.mode == Mode::MovePane {
            self.query.clear();
            return self.refilter();
        }
        self.verb = None;
        self.mode = Mode::Root;
        self.revealed = false;
        self.query.clear();
        self.refilter();
    }
    pub fn visible_rows(&self) -> &[Row] {
        if self.mode == Mode::Root && self.verb.is_none() && self.query.trim().is_empty() && !self.revealed {
            &[]
        } else {
            &self.rows
        }
    }
    pub fn selected_item(&self) -> Option<&Item> {
        self.visible_rows().get(self.selected).map(|r| &r.item)
    }
    pub fn is_browsing(&self) -> bool {
        self.folder_query().is_some()
    }
    fn folder_query(&self) -> Option<&str> {
        if self.verb.is_some() || self.mode == Mode::MovePane {
            return None;
        }
        if let Some((Category::Folders, text)) = Category::split(&self.query) {
            return Some(if text.is_empty() { "~/" } else { text });
        }
        (self.mode == Mode::NewSpace || split_path(&self.query).is_some()).then_some(&self.query)
    }
    /// Replace what the palette lists from; the query stays and the selection returns to the top.
    pub fn list(&mut self, spaces: Vec<OpenSpace>, panes: Vec<OpenPane>, artifacts: Vec<ArtifactInfo>, recents: Vec<RecentDir>, actions: Vec<PaletteAction>) {
        self.spaces = spaces;
        self.panes = panes;
        self.artifacts = artifacts;
        self.recents = recents;
        self.actions = actions;
        self.refilter();
    }
    /// What `item`'s row reads in this palette.
    pub fn row_title(&self, item: &Item) -> String {
        match item {
            Item::Recent { dir } if self.for_pane => last_component(dir).to_owned(),
            _ => item.title(),
        }
    }
    /// Switch to New Space mode with an empty field.
    pub fn enter_new_space(&mut self) {
        self.verb = None;
        self.mode = Mode::NewSpace;
        self.query.clear();
        self.refilter();
    }
    /// Show whether the window's wheeld is this Mac's, which decides whether Finder is offered.
    pub fn set_finder(&mut self, finder: bool) {
        self.finder = finder;
    }
    /// The browsing roots, as absolute paths.
    pub fn set_roots(&mut self, roots: Vec<String>) {
        self.roots = roots;
        self.refilter();
    }
    /// Keep the answer for `parent`, replacing the last one.
    pub fn listed(&mut self, parent: &str, listing: Listing) {
        self.listings.insert(listing_key(parent), listing);
        self.refilter();
    }
    /// The folder the query names the inside of, as it must be asked of the daemon, or None when
    /// the query is not a path or the palette is not in New Space mode.
    pub fn browsed_parent(&self) -> Option<String> {
        split_path(self.folder_query()?).map(|(parent, _)| listing_key(&parent))
    }
    /// Enter a folder without opening a space. Keep the typed parent for a listed child.
    pub fn tab(&mut self) {
        if !self.is_browsing() {
            return;
        }
        let Some(Item::Folder { path, .. }) = self.selected_item().cloned() else { return };
        self.browse_folder(&path);
    }
    pub fn browse_folder(&mut self, path: &str) {
        let child = self.browsed_listing().and_then(|l| l.dirs.iter().find(|d| d.path == path));
        let path = match (self.folder_query().and_then(split_path), child) {
            (Some((parent, _)), Some(child)) => format!("{parent}{}", child.name),
            _ => path.to_owned(),
        };
        self.type_text(&folder_path(&path));
    }
    pub fn browsed_listing(&self) -> Option<&Listing> {
        self.listings.get(&self.browsed_parent()?)
    }
    pub fn folder_to_open(&self) -> Option<&str> {
        let (_, filter) = split_path(self.folder_query()?)?;
        let listing = self.browsed_listing()?;
        if listing.error.is_some() {
            return None;
        }
        if filter.is_empty() {
            return Some(&listing.path);
        }
        listing.dirs.iter().find(|d| matches_name(&listing.path, &d.name, &filter)).map(|d| d.path.as_str())
    }
    pub fn up_folder(&self) -> Option<String> {
        let key = self.browsed_parent()?;
        // Use the expanded home to allow walking above it, even when reached through ~.
        let path = self.browsed_listing().map_or(key.as_str(), |l| &l.path);
        let path = listing_key(path);
        if let Some(share) = path.strip_prefix(r"\\")
            && share.split(path_separator(&path)).count() <= 2
        {
            return None;
        }
        let (parent, leaf) = split_path(&path)?;
        (!leaf.is_empty() && parent != "~/").then_some(parent)
    }
    pub fn type_text(&mut self, text: &str) {
        if text == self.query {
            return;
        }
        self.query = text.to_owned();
        self.revealed = false;
        self.refilter();
    }
    /// ↑ and ↓ stop at the first and last row.
    pub fn move_by(&mut self, by: isize) {
        if self.visible_rows().is_empty() {
            self.revealed = true;
            return;
        }
        self.selected = (self.selected as isize + by).clamp(0, self.rows.len() as isize - 1) as usize;
    }
    pub fn select(&mut self, index: usize) {
        if index < self.rows.len() {
            self.selected = index;
        }
    }
    fn refilter(&mut self) {
        self.rows = if self.mode == Mode::MovePane {
            move_rows(&self.move_spaces, &self.query)
        } else if let Some(query) = self.folder_query() {
            new_space_rows(&self.spaces, &self.recents, &self.roots, &self.listings, query)
        } else {
            verb_rows(self.verb, &self.spaces, &self.panes, &self.artifacts, &self.recents, &self.actions, &self.query)
        };
        self.selected = 0;
    }
}

/// Parse paths for the host the window is connected to, independent of the client's OS.
fn windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1) == Some(&b':')
        || path.starts_with(r"\\")
        || path.starts_with(r"~\")
}
fn matches_name(parent: &str, name: &str, query: &str) -> bool {
    name == query || windows_path(parent) && name.eq_ignore_ascii_case(query)
}
fn path_separator(path: &str) -> impl Fn(char) -> bool {
    let windows = windows_path(path);
    move |c| c == '/' || windows && c == '\\'
}
pub fn split_path(query: &str) -> Option<(String, String)> {
    let q = query.trim_start_matches(' ');
    if !(q == "~" || q.starts_with("~/") || q.starts_with('/') || windows_path(q)) {
        return q.strip_prefix('~').map(|rest| ("~/".into(), rest.into()));
    }
    match q.rfind(path_separator(q)) {
        Some(slash) => Some((q[..=slash].to_owned(), q[slash + 1..].to_owned())),
        None if q == "~" => Some(("~/".into(), String::new())),
        None if q.len() == 2 => Some((format!("{q}\\"), String::new())),
        None => None,
    }
}
/// Strip the browsing separator while keeping filesystem roots absolute.
pub fn listing_key(parent: &str) -> String {
    if parent.starts_with(r"~\") {
        return listing_key(&parent.replace('\\', "/"));
    }
    let trimmed = parent.trim_end_matches(path_separator(parent));
    if trimmed.is_empty() {
        return "/".into();
    }
    if windows_path(parent) && trimmed.ends_with(':') {
        return folder_path(parent);
    }
    trimmed.to_owned()
}
fn folder_path(path: &str) -> String {
    if path.ends_with(path_separator(path)) {
        return path.to_owned();
    }
    let separator = if windows_path(path) && path.contains('\\') { '\\' } else { '/' };
    format!("{path}{separator}")
}
pub fn last_component(path: &str) -> &str {
    let separator = path_separator(path);
    path.trim_end_matches(&separator).rsplit(separator).find(|p| !p.is_empty()).unwrap_or(path)
}

type Entry = (Item, Vec<String>);

/// New Space mode. A path query lists the subfolders of its folder, scored by the rest; any
/// other query scores the recent directories, roots and their subfolders. A folder the daemon
/// could not list shows its error.
pub fn new_space_rows(_spaces: &[OpenSpace], recents: &[RecentDir], roots: &[String], listings: &HashMap<String, Listing>, query: &str) -> Vec<Row> {
    let listed_folder = |d: &DirEntry| (Item::Folder { path: d.path.clone() }, vec![d.name.clone()]);
    let mut items: Vec<Entry> = vec![];
    let mut needle = query.to_owned();
    if let Some((parent, rest)) = split_path(query) {
        needle = rest;
        if let Some(listing) = listings.get(&listing_key(&parent)) {
            if let Some(error) = &listing.error {
                items.push((Item::Missing { path: parent, error: error.clone() }, vec![]));
            } else {
                items.extend(listing.dirs.iter().map(listed_folder));
            }
        }
    } else {
        let mut seen = std::collections::HashSet::new();
        let mut recent: Vec<&RecentDir> = recents.iter().collect();
        recent.sort_by_key(|r| std::cmp::Reverse(r.opened_ms));
        for r in recent {
            if seen.insert(r.dir.clone()) {
                items.push((Item::Folder { path: r.dir.clone() }, vec![r.dir.clone()]));
            }
        }
        for root in roots {
            if seen.insert(root.clone()) {
                items.push((Item::Folder { path: root.clone() }, vec![root.clone()]));
            }
            for d in listings.get(&listing_key(root)).map(|l| l.dirs.as_slice()).unwrap_or(&[]) {
                if seen.insert(d.path.clone()) {
                    items.push(listed_folder(d));
                }
            }
        }
    }
    let mut rows = match items.first() {
        Some((item @ Item::Missing { .. }, _)) => vec![Row { item: item.clone(), score: 0 }],
        _ => rank(items, &needle),
    };
    if let Some((parent, leaf)) = split_path(query)
        && !leaf.is_empty()
        && let Some(listing) = listings.get(&listing_key(&parent))
        && !listing.dirs.iter().any(|dir| matches_name(&listing.path, &dir.name, &leaf))
    {
        let path = format!("{parent}{leaf}");
        // Also let the daemon check literal paths omitted from the parent listing.
        let row = Row { item: Item::Folder { path }, score: 0 };
        if leaf.starts_with('.') || listing.error.is_some() {
            rows.insert(0, row);
        } else {
            rows.push(row);
        }
    }
    rows
}

/// Move mode: New Space, then every space grouped by session. With a query, the spaces it matches,
/// the session with the best match first, then New Space when it matches, so Return takes the best space.
pub fn move_rows(spaces: &[MoveSpace], query: &str) -> Vec<Row> {
    let mut items: Vec<Entry> = vec![(Item::MoveNewSpace, vec!["New Space".into()])];
    items.extend(spaces.iter().map(|s| (Item::MoveTo { id: s.id.clone(), name: s.name.clone(), session: s.session.clone() }, vec![s.name.clone(), format!("{} {}", s.session, s.name)])));
    let ranked = rank(items, query);
    let mut sessions: Vec<&str> = vec![];
    for row in &ranked {
        if let Item::MoveTo { session, .. } = &row.item
            && !sessions.contains(&session.as_str())
        {
            sessions.push(session);
        }
    }
    let last = if query.trim().is_empty() { 0 } else { sessions.len() + 1 };
    let group = |row: &Row| match &row.item {
        Item::MoveTo { session, .. } => 1 + sessions.iter().position(|s| s == session).unwrap_or(0),
        _ => last,
    };
    let mut rows: Vec<(usize, Row)> = ranked.iter().map(|r| (group(r), r.clone())).collect();
    rows.sort_by_key(|(g, _)| *g);
    rows.into_iter().map(|(_, r)| r).collect()
}

/// The desktop's root list. A verb chosen: its targets, searched by the query. No verb and no
/// query: the verbs that have something to act on, then the actions no verb claims. A query:
/// the verbs and every verb-and-target row together, so typing a folder finds what can be done
/// to it and typing a verb finds what it can be done to.
fn verb_rows(verb: Option<Verb>, spaces: &[OpenSpace], panes: &[OpenPane], artifacts: &[ArtifactInfo], recents: &[RecentDir], actions: &[PaletteAction], query: &str) -> Vec<Row> {
    let action_item = |a: &PaletteAction| if a.id == OPEN_FOLDER_ID { Item::OpenFolder } else { Item::Action { id: a.id.clone(), title: a.title.clone(), shortcut: a.shortcut.clone() } };
    let unclaimed = |a: &&PaletteAction| a.id != "new-space" && !Verb::ALL.iter().any(|v| v.claims(&a.id));
    let targets = |verb: Verb| -> Vec<Entry> {
        match verb {
            Verb::SwitchSpace => spaces.iter().map(|s| (Item::Space { id: s.id.clone(), name: s.name.clone() }, vec![format!("Switch to {}", s.name)])).collect(),
            Verb::CloseSpace => spaces.iter().map(|s| (Item::Target { verb, id: s.id.clone(), title: format!("Close Space {}", s.name), detail: String::new() }, vec![format!("Close Space {}", s.name)])).collect(),
            Verb::GoToPane => panes.iter().map(|p| (Item::Pane { id: p.id.clone(), space: p.space.clone(), name: p.name.clone(), space_name: p.space_name.clone(), session_name: p.session_name.clone(), here: p.here, order: p.order }, vec![p.name.clone(), format!("Go to {}", p.name), format!("{} {}", p.space_name, p.name)])).collect(),
            Verb::ClosePane => panes.iter().map(|p| (Item::Target { verb, id: p.id.clone(), title: format!("Close Pane {}", p.name), detail: format!("{} · {}", p.space_name, p.id) }, vec![format!("Close Pane {}", p.name), format!("{} {}", p.space_name, p.name)])).collect(),
            Verb::ShowArtifact => artifacts.iter().map(|a| (Item::Artifact { scope: a.scope, name: a.name.clone(), title: a.title.clone() }, vec![format!("Show {}", a.title), a.name.clone()])).collect(),
            Verb::NewPane | Verb::ChangePaneType => actions.iter().filter(|a| verb.claims(&a.id)).map(|a| (action_item(a), vec![a.title.clone()])).collect(),
        }
    };
    let populated: Vec<Verb> = Verb::ALL.into_iter().filter(|v| !targets(*v).is_empty()).collect();
    if let Some(verb) = verb {
        let mut items = targets(verb);
        // Another space's pane lists only once something is typed.
        if query.trim().is_empty() {
            let elsewhere: Vec<&str> = panes.iter().filter(|p| !p.here).map(|p| p.id.as_str()).collect();
            items.retain(|(item, _)| !matches!(item, Item::Pane { id, .. } | Item::Target { verb: Verb::ClosePane, id, .. } if elsewhere.contains(&id.as_str())));
        }
        return rank(items, query);
    }
    let (category, needle) = Category::split(query).map_or((None, query.trim()), |(category, text)| (Some(category), text));
    let categories = || Category::ALL.into_iter().map(|cat| (Item::Category(cat), vec![cat.name().to_owned()]));
    if needle == "?" && category.is_none() {
        return rank(categories().collect(), "");
    }
    let mut items: Vec<Entry> = populated.iter().map(|v| (Item::Verb(*v), vec![v.title().to_owned()])).collect();
    items.push((Item::NewSpaceMode, vec!["New Space…".into()]));
    for v in &populated {
        items.extend(targets(*v));
    }
    let mut recent: Vec<&RecentDir> = recents.iter().collect();
    recent.sort_by_key(|r| std::cmp::Reverse(r.opened_ms));
    for r in recent {
        items.push((Item::Recent { dir: r.dir.clone() }, vec![format!("New Space in {}", last_component(&r.dir)), r.dir.clone()]));
    }
    items.extend(actions.iter().filter(unclaimed).map(|a| (action_item(a), vec![a.title.clone()])));
    match category {
        Some(category) => items.retain(|(item, _)| category.includes(item)),
        None => items.extend(categories()),
    }
    rank(items, needle)
}

/// Every entry the query matches, best score first, ties in the entries' order; all of them in
/// order when the query is empty.
fn rank(items: Vec<Entry>, query: &str) -> Vec<Row> {
    let query = query.trim();
    if query.is_empty() {
        return items.into_iter().map(|(item, _)| Row { item, score: 0 }).collect();
    }
    let mut scored: Vec<(usize, Row)> = items.into_iter().enumerate().filter_map(|(i, (item, texts))| {
        let fuzzy = texts.iter().filter_map(|t| query_score(query, t)).max();
        let score = match &item {
            Item::Pane { id, name, space_name, session_name, here, order, .. } => pane_score(&Subject { pane_name: name, space_name, session_name, ids: &[id.as_str()], here: *here, order: *order, ..Default::default() }, query, fuzzy),
            Item::Space { name, .. } if pane_search::matched(&Subject { pane_name: name, ..Default::default() }, query).is_some() => Some(SPACE_TIER.saturating_add(fuzzy.unwrap_or(0))),
            _ => fuzzy,
        };
        score.map(|s| (i, Row { item, score: s }))
    }).collect();
    scored.sort_by(|a, b| b.1.score.cmp(&a.1.score).then(a.0.cmp(&b.0)));
    scored.into_iter().map(|(_, r)| r).collect()
}

/// A Space row whose name holds the words lists ahead of every pane.
const SPACE_TIER: i32 = 200_000_000;
/// Panes in the space the palette was opened from; another space's panes sit below, one step lower
/// per position in the sidebar, so each space's panes stay together and in sidebar order.
const HERE_TIER: i32 = 100_000_000;
const OTHER_TIER: i32 = 90_000_000;
const SPACE_STEP: i32 = 10_000;
/// Room for the fuzzy score inside one field's band; an exact name takes the top of it.
const FIELD_STEP: i32 = 1_000;

/// A pane's score from the pane-search ranker: its space's panes first, the other spaces after in
/// sidebar order, and inside a space a name match, then a space-name, then a session-name match,
/// the closer match first. A match only through machine, folder or ids lists below the fuzzy rows,
/// and a query that is no field's words (an abbreviation, a verb phrase) keeps its fuzzy score.
fn pane_score(subject: &Subject, query: &str, fuzzy: Option<i32>) -> Option<i32> {
    let Some(field) = pane_search::matched(subject, query) else { return fuzzy };
    let by = |tier: i32| tier - FIELD_STEP * (field as i32) + fuzzy.unwrap_or(0).clamp(0, FIELD_STEP - 1);
    Some(match field {
        Field::PaneName | Field::SpaceName | Field::SessionName if subject.here => by(HERE_TIER),
        Field::PaneName | Field::SpaceName | Field::SessionName => by(OTHER_TIER - SPACE_STEP * subject.order.min(3000) as i32),
        _ => fuzzy.unwrap_or(0).min(1),
    })
}

pub fn query_score(query: &str, text: &str) -> Option<i32> {
    if query.eq_ignore_ascii_case(text) {
        return Some(i32::MAX);
    }
    score(query, text).or_else(|| {
        // Each word must match. Allow reordered words when the full query is not a match.
        query.split_whitespace().map(|word| score(word, text)).sum::<Option<i32>>()
            .map(|score| score / 2)
    })
}

fn is_separator(c: char) -> bool {
    matches!(c, '/' | '-' | '_' | '.' | ' ')
}

/// The best score of the query's letters appearing in order in `text`, ignoring case, or None
/// when they do not. Each matched letter earns 1; 8 more at a word start (the text's start,
/// after `/ - _ .` or a space, or a capital after a lowercase letter); 5 more when it follows
/// the previous matched letter directly; 3 more inside the path's last component. A gap
/// between two matched letters costs 1 per skipped letter, capped at 3.
pub fn score(query: &str, text: &str) -> Option<i32> {
    let want: Vec<char> = query.to_lowercase().chars().collect();
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    // Lowercasing can change the length (`İ`); positions would then point at other letters.
    if lower.len() != chars.len() || want.is_empty() || want.len() > chars.len() {
        return None;
    }
    let last_start = chars.iter().rposition(|&c| c == '/').map(|i| i + 1).unwrap_or(0);
    let base = |j: usize| -> i32 {
        let mut s = 1;
        if j == 0 || is_separator(chars[j - 1]) || (chars[j].is_uppercase() && chars[j - 1].is_lowercase()) {
            s += 8;
        }
        if j >= last_start && last_start > 0 {
            s += 3;
        }
        s
    };
    // best[j]: the best score with the query's letters so far matched, the latest at text position j.
    let mut best: Vec<Option<i32>> = (0..chars.len()).map(|j| (lower[j] == want[0]).then(|| base(j))).collect();
    for &letter in &want[1..] {
        let mut next: Vec<Option<i32>> = vec![None; chars.len()];
        for j in 0..chars.len() {
            if lower[j] != letter {
                continue;
            }
            let top = (0..j).filter_map(|i| best[i].map(|b| b + if i == j - 1 { 5 } else { -((j - i - 1).min(3) as i32) })).max();
            next[j] = top.map(|t| t + base(j));
        }
        best = next;
    }
    best.into_iter().flatten().max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> CommandPalette {
        let mut p = CommandPalette::new(Mode::Root);
        let action = |id: &str, title: &str, shortcut: &str| PaletteAction { id: id.into(), title: title.into(), shortcut: shortcut.into() };
        p.list(
            vec![OpenSpace { id: "s1".into(), name: "wheel".into() }],
            vec![OpenPane { id: "p1".into(), space: "s1".into(), space_name: "wheel".into(), session_name: "Main".into(), here: true, order: 0, name: "Terminal".into() }],
            vec![],
            vec![RecentDir { dir: "/w/other".into(), opened_ms: 5 }, RecentDir { dir: "/w/wheel".into(), opened_ms: 9 }],
            vec![action("split-right", "Split Right", "⌘D"), action("close-pane", "Close Pane", "⌘W"), action("new-space", "New Space…", "⌘T"), action(OPEN_FOLDER_ID, "Open Folder…", "⌘O")],
        );
        p
    }

    #[test]
    fn move_mode_lists_new_space_then_each_sessions_spaces_and_searches_them() {
        let mut p = CommandPalette::moving("p7", "daemon render");
        let space = |id: &str, name: &str, session: &str| MoveSpace { id: id.into(), name: name.into(), session: session.into() };
        p.list_moves(vec![space("s1", "wheel", "projects"), space("s2", "stopshoot", "games"), space("s3", "gamma", "projects"), space("s4", "spacehop", "games")]);
        assert_eq!(p.moving_pane(), Some(("p7", "daemon render")));
        let ids = |p: &CommandPalette| p.visible_rows().iter().map(Row::id).collect::<Vec<_>>();
        assert_eq!(ids(&p), ["move:new-space", "move:s1", "move:s3", "move:s2", "move:s4"]);
        assert_eq!((p.heading(0), p.heading(1), p.heading(2), p.heading(3), p.heading(4)), (None, Some("projects"), None, Some("games"), None));
        assert!(!p.is_staged(), "Esc on an empty field closes move mode");
        // The best match's session comes first, and its spaces stay together.
        p.type_text("ga");
        assert_eq!(ids(&p), ["move:s2", "move:s4", "move:s3"]);
        assert_eq!((p.heading(0), p.heading(2)), (Some("games"), Some("projects")));
        // New Space matches "spa" too, but after the space, so Return moves to spacehop.
        p.type_text("spa");
        assert_eq!(ids(&p), ["move:s4", "move:new-space"]);
        p.type_text("~/");
        assert!(!p.is_browsing(), "a path is a search here, never a folder listing");
        p.leave_stage();
        assert_eq!((p.mode, p.query.as_str(), p.visible_rows().len()), (Mode::MovePane, "", 5));
    }

    #[test]
    fn the_root_opens_neutral_and_down_reveals_entries() {
        let mut p = palette();
        assert!(p.visible_rows().is_empty());
        assert!(p.selected_item().is_none());
        p.move_by(1);
        assert!(p.visible_rows().iter().any(|row| row.id() == "action:open-folder"));
        assert!(p.visible_rows().iter().any(|row| row.id() == "category:spaces"));
        assert_eq!(p.selected, 0);
    }

    #[test]
    fn categories_are_discoverable_and_direct_commands_match_reordered_terms() {
        let mut p = palette();
        p.type_text("right split");
        assert_eq!(p.rows[0].id(), "action:split-right");
        p.type_text("spac");
        assert!(p.rows.iter().any(|row| row.id() == "category:spaces"));
        p.type_text("?");
        assert_eq!(p.rows.len(), 5);
        p.type_text("spaces: wh");
        assert_eq!(p.rows.iter().map(Row::id).collect::<Vec<_>>(), ["space:s1"]);
        p.type_text("panes: term");
        assert_eq!(p.rows.iter().map(Row::id).collect::<Vec<_>>(), ["pane:p1"]);
        p.type_text("folders: ");
        assert_eq!(p.browsed_parent().as_deref(), Some("~"));
        p.type_text("/srv/projects/");
        assert_eq!(p.browsed_parent().as_deref(), Some("/srv/projects"));
        p.type_text(r"D:\Projects\");
        assert_eq!(p.browsed_parent().as_deref(), Some(r"D:\Projects"));
    }

    #[test]
    fn a_verb_lists_its_targets_and_steps_back() {
        let mut p = palette();
        p.enter(Verb::NewPane);
        assert!(p.is_staged());
        assert_eq!(p.placeholder(), "New Pane — pick one");
        assert_eq!(p.rows.iter().map(Row::id).collect::<Vec<_>>(), ["action:split-right"]);
        p.leave_stage();
        assert!(!p.is_staged());
        assert!(p.visible_rows().is_empty());
    }

    #[test]
    fn a_query_searches_verbs_targets_and_folders_together() {
        let mut p = palette();
        p.type_text("split");
        assert_eq!(p.rows[0].id(), "action:split-right");
        p.type_text("other");
        assert_eq!(p.rows[0].id(), "recent:/w/other");
        assert_eq!(p.rows[0].item.title(), "New Space in other");
        p.type_text("close pane");
        assert!(p.rows.iter().any(|r| r.id() == "verb:closePane"));
        assert!(p.rows.iter().any(|r| r.id() == "target:closePane/p1"));
        p.type_text("zzzz");
        assert!(p.rows.is_empty());
    }

    #[test]
    fn new_space_mode_lists_recents_then_roots_and_tab_completes() {
        let mut p = palette();
        p.enter_new_space();
        assert_eq!(p.mode, Mode::NewSpace);
        p.set_roots(vec!["~/Projects".into()]);
        let dir = |name: &str, path: &str| DirEntry { name: name.into(), path: path.into() };
        p.listed("~/Projects", Listing { path: "/h/Projects".into(), dirs: vec![dir("alpha", "/h/Projects/alpha"), dir("wheel", "/w/wheel")], error: None });
        let ids: Vec<String> = p.rows.iter().map(Row::id).collect();
        assert_eq!(ids, ["folder:/w/wheel", "folder:/w/other", "folder:~/Projects", "folder:/h/Projects/alpha"]);
        assert_eq!(p.rows[0].item.detail(), "/w/wheel");
        p.type_text("~/Pro");
        assert_eq!(p.browsed_parent().as_deref(), Some("~"));
        p.listed("~/", Listing { path: "/h".into(), dirs: vec![dir("Projects", "/h/Projects")], error: None });
        assert_eq!(p.rows[0].id(), "folder:/h/Projects");
        p.tab();
        assert_eq!(p.query, "~/Projects/");
        assert_eq!(p.rows.iter().map(Row::id).collect::<Vec<_>>(), ["folder:/h/Projects/alpha", "folder:/w/wheel"]);
        p.type_text("/nowhere/");
        p.listed("/nowhere", Listing { path: "/nowhere".into(), dirs: vec![], error: Some("no such folder".into()) });
        assert_eq!(p.rows[0].item.title(), "no such folder");
    }

    #[test]
    fn a_window_on_another_machine_offers_no_finder() {
        let mut p = palette();
        p.enter_new_space();
        p.set_finder(false);
        assert!(!p.finder);
        p.type_text("~/");
        p.listed("~/", Listing { path: "/h".into(), dirs: vec![DirEntry { name: "src".into(), path: "/home/me/src".into() }], error: None });
        assert_eq!(p.rows.iter().map(Row::id).collect::<Vec<_>>(), ["folder:/home/me/src"]);
    }

    #[test]
    fn browsing_home_can_reach_a_nested_or_hidden_folder_and_open_it() {
        let mut p = CommandPalette::new(Mode::NewSpace);
        p.set_finder(false);
        p.type_text("~/");
        assert_eq!(p.folder_to_open(), None);
        p.listed("~", Listing {
            path: "/home/me".into(),
            dirs: vec![DirEntry { name: "Projects".into(), path: "/home/me/Projects".into() }],
            error: None,
        });
        assert_eq!(p.up_folder().as_deref(), Some("/home/"));
        p.tab();
        assert_eq!(p.browsed_parent().as_deref(), Some("~/Projects"));
        p.listed("~/Projects", Listing { path: "/home/me/Projects".into(), dirs: vec![], error: None });
        assert_eq!(p.folder_to_open(), Some("/home/me/Projects"));
        p.type_text("~/Projects/.hidden");
        p.tab();
        assert_eq!(p.query, "~/Projects/.hidden/");
        p.listed("~/Projects/.hidden", Listing {
            path: "/home/me/Projects/.hidden".into(),
            dirs: vec![],
            error: Some("permission denied".into()),
        });
        assert_eq!(p.folder_to_open(), None);
        assert_eq!(p.up_folder().as_deref(), Some("/home/me/Projects/"));
    }

    #[test]
    fn windows_paths_browse_without_using_the_clients_path_rules() {
        let mut p = CommandPalette::new(Mode::NewSpace);
        p.set_finder(false);
        p.type_text(r"D:\Projects");
        assert_eq!(p.browsed_parent().as_deref(), Some(r"D:\"));
        p.listed(r"D:\", Listing {
            path: r"D:\".into(),
            dirs: vec![DirEntry { name: "Projects".into(), path: r"D:\Projects".into() }],
            error: None,
        });
        assert_eq!(p.folder_to_open(), Some(r"D:\Projects"));
        p.tab();
        assert_eq!(p.query, r"D:\Projects\");
        p.listed(r"D:\Projects", Listing { path: r"D:\Projects".into(), dirs: vec![], error: None });
        assert_eq!(p.folder_to_open(), Some(r"D:\Projects"));
        assert_eq!(p.up_folder().as_deref(), Some(r"D:\"));
        p.type_text(r"\\host\share\");
        assert_eq!(p.browsed_parent().as_deref(), Some(r"\\host\share"));
        assert_eq!(p.up_folder(), None);
        p.type_text(r"~\Projects\");
        assert_eq!(p.browsed_parent().as_deref(), Some("~/Projects"));
        assert_eq!(last_component(r"D:\Projects\"), "Projects");
    }

    #[test]
    fn scoring_prefers_word_starts_and_runs() {
        assert!(score("wh", "/w/wheel") > score("wh", "/w/awhile"));
        assert!(score("sr", "Split Right").unwrap() > score("sr", "sort").unwrap());
        assert_eq!(score("x", "abc"), None);
        assert_eq!(split_path("~proj"), Some(("~/".into(), "proj".into())));
        assert_eq!(listing_key("/a/b//"), "/a/b");
        assert_eq!(last_component("/a/b/"), "b");
    }

    #[test]
    fn a_space_named_for_the_words_lists_before_a_pane_that_matches_only_through_its_space() {
        let spaces = vec![OpenSpace { id: "s1".into(), name: "wheel".into() }];
        let pane = |id: &str, name: &str| OpenPane { id: id.into(), space: "s1".into(), space_name: "wheel".into(), session_name: "Main".into(), here: false, order: 0, name: name.into() };
        let panes = vec![pane("p1", "Fix lookalike names"), pane("p2", "Wheel palette")];
        let rows = verb_rows(None, &spaces, &panes, &[], &[], &[], "wheel");
        let ids: Vec<String> = rows.iter().map(Row::id).collect();
        let at = |id: &str| ids.iter().position(|x| x == id).unwrap();
        assert!(at("space:s1") < at("pane:p1"), "{ids:?}");
    }

    #[test]
    fn an_exact_name_does_not_overflow_and_an_abbreviation_still_finds_the_pane() {
        let panes = vec![OpenPane { id: "p1".into(), space: "s1".into(), space_name: "wheel".into(), session_name: "Main".into(), here: true, order: 0, name: "Terminal".into() }];
        let exact = verb_rows(Some(Verb::GoToPane), &[], &panes, &[], &[], &[], "Terminal");
        assert_eq!(exact.len(), 1);
        assert!(exact[0].score > 0);
        assert_eq!(verb_rows(Some(Verb::GoToPane), &[], &panes, &[], &[], &[], "trm").len(), 1);
    }

    #[test]
    fn go_to_pane_and_close_pane_list_only_this_space_until_something_is_typed() {
        let pane = |id: &str, here: bool| OpenPane { id: id.into(), space: "s".into(), space_name: "wheel".into(), session_name: "Main".into(), here, order: 0, name: "Terminal".into() };
        let panes = vec![pane("p1", true), pane("p2", false)];
        let ids = |verb, query| verb_rows(Some(verb), &[], &panes, &[], &[], &[], query).iter().map(Row::id).collect::<Vec<_>>();
        for verb in [Verb::GoToPane, Verb::ClosePane] {
            assert_eq!(ids(verb, "").len(), 1);
            assert_eq!(ids(verb, "term").len(), 2);
        }
    }

    #[test]
    fn this_spaces_panes_list_before_another_spaces_even_when_that_pane_is_named_for_the_words() {
        let pane = |id: &str, name: &str, space: &str, here: bool, order: usize| OpenPane { id: id.into(), space: space.into(), space_name: space.into(), session_name: "Main".into(), here, order, name: name.into() };
        let panes = vec![pane("p1", "Composer", "wheel", true, 0), pane("p2", "Wheel GPUI", "ios", false, 1), pane("p3", "Chromecast", "wheel", false, 2)];
        let ids: Vec<String> = verb_rows(Some(Verb::GoToPane), &[], &panes, &[], &[], &[], "wheel").iter().map(Row::id).collect();
        assert_eq!(ids, ["pane:p1", "pane:p2", "pane:p3"]);
    }

    #[test]
    fn the_pane_named_exactly_leads_its_space() {
        let pane = |id: &str, name: &str| OpenPane { id: id.into(), space: "s1".into(), space_name: "s".into(), session_name: "Main".into(), here: true, order: 0, name: name.into() };
        let panes = vec![pane("p1", "Fix wheel palette"), pane("p2", "wheel")];
        let ids: Vec<String> = verb_rows(Some(Verb::GoToPane), &[], &panes, &[], &[], &[], "wheel").iter().map(Row::id).collect();
        assert_eq!(ids, ["pane:p2", "pane:p1"]);
    }
}
