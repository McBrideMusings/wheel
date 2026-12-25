//! The pane picker an empty pane shows: the shortcut tiles, the search field and one list of every
//! pane type: Wheel's own, each plugin's panes under its name, and the folder's artifacts. Pure state and the ranker, so the view draws it and a
//! check reads it back. The ranker's cases live in `clients/shared/pane-picker-ranker.json`, the
//! fixture the Swift ranker reads too.
use crate::header;
use serde::Deserialize;

/// What a picked item turns the pane into. The order is the ranker's tie-break.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Terminal,
    Browser,
    Bookmark,
    Agent,
    Files,
    Plugin,
    Artifact,
    Settings,
}
impl Kind {
    /// The word a list row shows at its right.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Terminal => "terminal",
            Kind::Browser => "browser",
            Kind::Bookmark => "bookmark",
            Kind::Agent => "agent",
            Kind::Files => "files",
            Kind::Plugin => "plugin",
            Kind::Artifact => "artifact",
            Kind::Settings => "wheel",
        }
    }
}

/// One thing the picker can open: `terminal`, `browser`, `agent:<name>`, `plugin:<plugin>/<pane>`
/// or `artifact:<scope>/<name>`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    /// An artifact's title; the name for everything else.
    pub title: String,
    /// A plugin pane's plugin icon, a Lucide name.
    #[serde(default)]
    pub icon: Option<String>,
    /// Text a search also matches and no row draws: a grouped pane's plugin and name.
    #[serde(default)]
    pub also: String,
    /// A grouped pane's title as its plugin wrote it, for a list with no headings.
    #[serde(default)]
    pub own: String,
}
impl Item {
    pub fn new(id: impl Into<String>, kind: Kind, name: impl Into<String>, title: impl Into<String>) -> Self {
        Self { id: id.into(), kind, name: name.into(), title: title.into(), icon: None, also: String::new(), own: String::new() }
    }
    /// The tile the item's pane draws once opened.
    pub fn tile(&self) -> header::Tile {
        let kind = match self.kind {
            Kind::Terminal => "terminal",
            Kind::Browser | Kind::Bookmark => "browser",
            Kind::Agent => "agent",
            Kind::Files => "files",
            Kind::Plugin => "plugin",
            Kind::Artifact => "web",
            Kind::Settings => "settings",
        };
        header::kind_tile(kind, self.agent())
    }
    /// The agent an `agent:<name>` item starts.
    pub fn agent(&self) -> Option<&str> {
        self.id.strip_prefix("agent:")
    }
    pub fn url(&self) -> Option<&str> {
        self.id.strip_prefix("bookmark:")
    }
    /// The title is a line of its own only when it says something the name does not.
    pub fn has_title(&self) -> bool {
        self.title != self.name
    }
}

/// Wheel's own pane types, in order: Terminal, every agent wheeld knows (with whether it was
/// found), Browser, Files.
pub fn builtins(agents: &[wheel_proto::AgentInfo]) -> Vec<(Item, bool)> {
    let mut out = vec![(Item::new("terminal", Kind::Terminal, "Terminal", "Terminal"), true)];
    out.extend(agents.iter().map(|a| {
        let name = crate::pane_menu::capitalized(&a.name);
        (Item::new(format!("agent:{}", a.name), Kind::Agent, name.clone(), name), a.found)
    }));
    out.push((Item::new("browser", Kind::Browser, "Browser", "Browser"), true));
    out.push((Item::new("files", Kind::Files, "Files", "Files"), true));
    out
}

/// The number of shortcut tiles.
pub const SHORTCUTS: usize = 5;

/// The person's shortcut tiles, as item ids; empty until they choose, which draws the first
/// [`SHORTCUTS`] of Wheel's own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shortcuts(pub Vec<String>);
impl crate::prefs::Pref for Shortcuts {
    const FILE: &'static str = "pane-shortcuts";
    const WHAT: &'static str = "pane shortcuts";
    fn parse(text: &str) -> Option<Self> {
        Some(Self(text.lines().filter(|l| !l.is_empty()).take(SHORTCUTS).map(str::to_owned).collect()))
    }
    fn text(&self) -> String {
        self.0.iter().map(|id| format!("{id}\n")).collect()
    }
}

/// The tiles to draw, each with whether it can open here. `items` is everything the folder offers
/// (an agent that was not found is left out of it); a chosen item it lacks keeps its slot, named
/// from its id and disabled.
pub fn shortcuts(chosen: &Shortcuts, builtins: &[(Item, bool)], items: &[Item]) -> Vec<(Item, bool)> {
    if chosen.0.is_empty() {
        return builtins.iter().take(SHORTCUTS).cloned().collect();
    }
    chosen.0.iter().map(|id| {
        if let Some(found) = builtins.iter().find(|(i, _)| i.id == *id) {
            return found.clone();
        }
        items.iter().find(|i| i.id == *id).map_or_else(|| (unlisted(id), false), |i| (i.clone(), true))
    }).collect()
}

/// A chosen item the folder does not offer, as far as its id says what it was.
fn unlisted(id: &str) -> Item {
    let kind = match id.split_once(':').map_or(id, |(kind, _)| kind) {
        "agent" => Kind::Agent,
        "plugin" => Kind::Plugin,
        "artifact" => Kind::Artifact,
        _ => Kind::Terminal,
    };
    let name = crate::pane_menu::capitalized(id.rsplit(['/', ':']).next().unwrap_or(id));
    Item::new(id, kind, name.clone(), name)
}

/// One plugin and the panes it registers.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub plugin: String,
    pub title: String,
    pub icon: Option<String>,
    pub items: Vec<Item>,
}

/// A plugin's heading: its id with hyphens as spaces, capitalized.
fn group_title(id: &str) -> String {
    crate::pane_menu::capitalized(&id.replace('-', " "))
}

fn group(p: &wheel_proto::PluginInfo) -> Group {
    let title = group_title(&p.id);
    // A pane of items fills a footer or the usage strip; it is not one to open.
    let panes = || p.panes.iter().filter(|pane| pane.items.is_none());
    let many = panes().count() > 1;
    let items = panes().map(|pane| {
        // Under its plugin's heading a pane drops the heading's words from its own title.
        let short = pane.title.strip_prefix(&title).and_then(|rest| rest.strip_prefix(' ')).filter(|_| many).unwrap_or(&pane.title);
        let mut item = Item::new(format!("plugin:{}/{}", p.id, pane.id), Kind::Plugin, short, short);
        item.icon = p.icon.clone();
        if many {
            item.also = format!("{title} {short}");
            item.own = pane.title.clone();
        }
        item
    }).collect();
    Group { plugin: p.id.clone(), title, icon: p.icon.clone(), items }
}

/// The folder's bookmarks as rows: the title, with the address under it.
pub fn bookmarks(entries: &[wheel_proto::BookmarkInfo]) -> Vec<Item> {
    entries.iter().map(|b| Item::new(format!("bookmark:{}", b.url), Kind::Bookmark, b.title.clone(), b.url.clone())).collect()
}

/// The list's own entry for Wheel's settings.
pub fn settings_item() -> Item {
    Item::new("settings", Kind::Settings, "Settings", "Settings")
}

/// An artifact's item id: `artifact:<scope>/<name>`.
pub fn artifact_id(a: &wheel_proto::ArtifactInfo) -> String {
    format!("artifact:{}/{}", scope_name(a.scope), a.name)
}

/// What a folder adds to Wheel's own pane types: its plugins, each with its panes, then its
/// artifacts by name (a project's ahead of a machine's of the same name).
pub fn listed(plugins: &[wheel_proto::PluginInfo], artifacts: &[wheel_proto::ArtifactInfo]) -> (Vec<Group>, Vec<Item>) {
    // `plugin_ls` lists every copy of an id, the one a pane runs first.
    let mut seen = std::collections::HashSet::new();
    let groups = plugins.iter().filter(|p| seen.insert(&p.id)).filter(|p| !p.panes.is_empty()).map(group).collect();
    let mut sorted: Vec<&wheel_proto::ArtifactInfo> = artifacts.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name).then((a.scope != wheel_proto::ArtifactScope::Project).cmp(&(b.scope != wheel_proto::ArtifactScope::Project))));
    let artifacts = sorted.into_iter().map(|a| Item::new(artifact_id(a), Kind::Artifact, a.name.clone(), a.title.clone())).collect();
    (groups, artifacts)
}

/// Everything a picker searches: Wheel's own types that can open, Settings, every plugin pane and
/// every artifact.
pub fn every(builtins: &[(Item, bool)], groups: &[Group], artifacts: &[Item]) -> Vec<Item> {
    builtins.iter().filter(|(_, found)| *found).map(|(i, _)| i.clone())
        .chain([settings_item()])
        .chain(groups.iter().flat_map(|g| g.items.iter().cloned()))
        .chain(artifacts.iter().cloned())
        .collect()
}

/// A ranked item: its score (lower first) and the character offsets of its name and title the
/// query matched.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub item: Item,
    pub score: f32,
    pub name_match: Vec<usize>,
    pub title_match: Vec<usize>,
}

/// Every item the query keeps, best first: a name prefix (0), contiguous in the name (1),
/// contiguous in the title (2), scattered in the name (3 + span/100), scattered in the title
/// (4 + span/100); ties by kind, then name. Case-insensitive; an empty query keeps nothing.
pub fn rank(items: &[Item], query: &str) -> Vec<Hit> {
    let want: Vec<char> = query.to_lowercase().chars().collect();
    if want.is_empty() {
        return vec![];
    }
    let mut hits: Vec<Hit> = items.iter().filter_map(|item| score(item, &want)).collect();
    hits.sort_by(|a, b| a.score.total_cmp(&b.score).then(a.item.kind.cmp(&b.item.kind)).then_with(|| a.item.name.to_lowercase().cmp(&b.item.name.to_lowercase())).then_with(|| a.item.name.cmp(&b.item.name)));
    hits
}

fn score(item: &Item, want: &[char]) -> Option<Hit> {
    let name = lowered(&item.name)?;
    let title = if item.has_title() { lowered(&item.title) } else { None };
    let hit = |score: f32, name_match: Vec<usize>, title_match: Vec<usize>| Some(Hit { item: item.clone(), score, name_match, title_match });
    if name.starts_with(want) {
        return hit(0., (0..want.len()).collect(), vec![]);
    }
    if let Some(at) = find(&name, want) {
        return hit(1., (at..at + want.len()).collect(), vec![]);
    }
    if let Some(at) = title.as_deref().and_then(|t| find(t, want)) {
        return hit(2., vec![], (at..at + want.len()).collect());
    }
    if let Some(offsets) = scattered(&name, want) {
        return hit(3. + span(&offsets), offsets, vec![]);
    }
    if let Some(offsets) = title.as_deref().and_then(|t| scattered(t, want)) {
        return hit(4. + span(&offsets), vec![], offsets);
    }
    let also = lowered(&item.also)?;
    if find(&also, want).is_some() {
        return hit(2.5, vec![], vec![]);
    }
    if let Some(offsets) = scattered(&also, want) {
        return hit(5. + span(&offsets), vec![], vec![]);
    }
    None
}

/// The text's characters lowercased, or none when lowercasing changes its length (`İ`): offsets
/// into it would then point at the wrong characters.
fn lowered(text: &str) -> Option<Vec<char>> {
    let chars: Vec<char> = text.to_lowercase().chars().collect();
    (chars.len() == text.chars().count()).then_some(chars)
}

fn find(text: &[char], want: &[char]) -> Option<usize> {
    (want.len() <= text.len()).then(|| (0..=text.len() - want.len()).find(|&s| text[s..s + want.len()] == *want)).flatten()
}

fn span(offsets: &[usize]) -> f32 {
    (offsets[offsets.len() - 1] - offsets[0]) as f32 / 100.
}

/// The query's letters in order, over the tightest stretch of the text that holds them.
fn scattered(text: &[char], want: &[char]) -> Option<Vec<usize>> {
    let mut best: Option<Vec<usize>> = None;
    for start in (0..text.len()).filter(|&i| text[i] == want[0]) {
        let mut out = vec![start];
        let mut from = start + 1;
        for &c in &want[1..] {
            let Some(i) = text[from..].iter().position(|&x| x == c) else { break };
            out.push(from + i);
            from += i + 1;
        }
        if out.len() == want.len() && best.as_ref().is_none_or(|b| span(&out) < span(b)) {
            best = Some(out);
        }
    }
    best
}

/// The search state of one empty pane.
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub query: String,
    /// Index into the ranked rows; 0 when there are none.
    pub selected: usize,
    /// Whether typing goes into the field. An empty pane starts with it; Esc on an empty query
    /// gives it back to the pane.
    pub field_focused: bool,
}
/// A pane that just became empty: no query, the field holding the keys.
impl Default for Picker {
    fn default() -> Self {
        Self { query: String::new(), selected: 0, field_focused: true }
    }
}
impl Picker {
    pub fn type_text(&mut self, text: &str) {
        if text != self.query {
            self.query = text.to_owned();
            self.selected = 0;
        }
    }
    /// ↑ and ↓ stop at the first and last of `count` rows.
    pub fn move_by(&mut self, by: isize, count: usize) {
        if count > 0 {
            self.selected = (self.selected as isize + by).clamp(0, count as isize - 1) as usize;
        }
    }
    /// Esc: the query first, then the field's focus.
    pub fn escape(&mut self) {
        if self.query.is_empty() {
            self.field_focused = false;
        } else {
            self.type_text("");
        }
    }
}

pub fn scope_name(scope: wheel_proto::ArtifactScope) -> &'static str {
    match scope {
        wheel_proto::ArtifactScope::Project => "project",
        wheel_proto::ArtifactScope::Machine => "machine",
    }
}

pub const HINTS: [(&str, &str); 3] = [("↑↓", "move"), ("↩", "open"), ("esc", "leave empty")];

pub const PLACEHOLDER: &str = "Search pane types";
/// The text at the field's right: what Return opens at rest, the count while typing.
pub fn count(query: &str, shown: usize, total: usize, at_rest: &str) -> String {
    if query.is_empty() { format!("↩ {at_rest}") } else { format!("{shown} of {total}") }
}
/// Under a query that matched nothing.
pub const ESCAPE_HINT: &str = "esc clears";
pub fn no_match(query: &str) -> String {
    format!("No match for “{query}”")
}

/// Byte ranges of `text` covering the characters at `offsets`, merged where they touch.
pub fn byte_ranges(text: &str, offsets: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = vec![];
    for (i, (at, ch)) in text.char_indices().enumerate() {
        if offsets.contains(&i) {
            match out.last_mut() {
                Some(last) if last.end == at => last.end = at + ch.len_utf8(),
                _ => out.push(at..at + ch.len_utf8()),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Fixture {
        items: Vec<Item>,
        cases: Vec<Case>,
    }
    #[derive(Deserialize)]
    struct Case {
        query: String,
        expect: Vec<String>,
    }

    #[test]
    fn a_plugin_id_with_two_copies_lists_the_first_once() {
        let package = |scope: &str, title: &str| serde_json::from_value::<wheel_proto::PluginInfo>(serde_json::json!({"id": "demo", "version": "1", "scope": scope, "panes": [{"id": "main", "title": title, "script": "main.luau"}]})).unwrap();
        let (groups, _) = listed(&[package("project", "Mine"), package("machine", "Theirs")], &[]);
        assert_eq!(groups.iter().flat_map(|g| &g.items).map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Mine"]);
    }

    #[test]
    fn a_plugins_panes_sit_under_its_name_and_are_found_by_it() {
        let package: wheel_proto::PluginInfo = serde_json::from_value(serde_json::json!({"id": "wheelhouse", "version": "1", "scope": "machine", "icon": "ship-wheel", "panes": [{"id": "all", "title": "Wheelhouse", "script": "a.luau"}, {"id": "inbox", "title": "Wheelhouse Inbox", "script": "b.luau"}]})).unwrap();
        let (groups, _) = listed(&[package], &[]);
        assert_eq!((groups[0].title.as_str(), groups[0].icon.as_deref()), ("Wheelhouse", Some("ship-wheel")));
        assert_eq!(groups[0].items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Wheelhouse", "Inbox"]);
        assert!(groups[0].items.iter().all(|i| !i.has_title()));
        assert_eq!(rank(&groups[0].items, "wheelhouse in")[0].item.id, "plugin:wheelhouse/inbox");
    }

    #[test]
    fn shortcuts_are_wheels_first_five_until_chosen_and_keep_a_missing_slot() {
        let builtins = builtins(&[]);
        let items = every(&builtins, &[], &[]);
        let ids = |s: &Shortcuts| shortcuts(s, &builtins, &items).into_iter().map(|(i, on)| (i.id, on)).collect::<Vec<_>>();
        assert_eq!(ids(&Shortcuts::default()), [("terminal".to_owned(), true), ("browser".to_owned(), true), ("files".to_owned(), true)]);
        let chosen = <Shortcuts as crate::prefs::Pref>::parse("files\nplugin:gone/x\n").unwrap();
        assert_eq!(ids(&chosen), [("files".to_owned(), true), ("plugin:gone/x".to_owned(), false)]);
    }

    #[test]
    fn the_shared_fixture_ranks_as_written() {
        let fixture: Fixture = serde_json::from_str(include_str!("../../../shared/pane-picker-ranker.json")).unwrap();
        for case in fixture.cases {
            let got: Vec<String> = rank(&fixture.items, &case.query).into_iter().map(|h| h.item.id).collect();
            assert_eq!(got, case.expect, "query {:?}", case.query);
        }
    }

    #[test]
    fn hits_carry_the_offsets_they_matched() {
        let items = [Item::new("artifact:project/dash", Kind::Artifact, "dash", "Dashboard"), Item::new("plugin:work/beads", Kind::Plugin, "Beads", "Beads")];
        let hits = rank(&items, "DA");
        assert_eq!((hits[0].name_match.clone(), hits[0].score), (vec![0, 1], 0.));
        let hits = rank(&items, "bd");
        assert_eq!(hits.iter().map(|h| (h.item.kind, h.name_match.clone(), h.title_match.clone())).collect::<Vec<_>>(), [(Kind::Plugin, vec![0, 3], vec![]), (Kind::Artifact, vec![], vec![4, 8])]);
        assert!(rank(&items, "").is_empty());
    }

    #[test]
    fn an_item_draws_the_tile_of_the_pane_it_opens() {
        let tile = |id: &str, kind| Item::new(id, kind, "n", "n").tile().name();
        assert_eq!(tile("terminal", Kind::Terminal), "terminal");
        assert_eq!(["claude", "codex", "pi", "other"].map(|a| tile(&format!("agent:{a}"), Kind::Agent)), ["claude", "codex", "pi", "AI"]);
        assert_eq!([tile("browser", Kind::Browser), tile("plugin:a/b", Kind::Plugin), tile("artifact:project/a", Kind::Artifact)], ["browser", "◇", "≡"]);
    }

    #[test]
    fn scattered_takes_the_tightest_stretch() {
        let text: Vec<char> = "a-b-xab".chars().collect();
        assert_eq!(scattered(&text, &['a', 'b']), Some(vec![5, 6]));
    }

    #[test]
    fn escape_clears_then_leaves_the_field() {
        let mut p = Picker::default();
        p.type_text("x");
        p.escape();
        assert_eq!((p.query.as_str(), p.field_focused), ("", true));
        p.escape();
        assert!(!p.field_focused);
    }

    #[test]
    fn counts_and_ranges() {
        assert_eq!(count("", 0, 161, "Terminal"), "↩ Terminal");
        assert_eq!(count("bead", 10, 161, "Terminal"), "10 of 161");
        assert_eq!(byte_ranges("é-beads", &[2, 3, 4, 5]), [3..7]);
        assert_eq!(byte_ranges("beads", &[0, 3]), [0..1, 3..4]);
    }

    #[test]
    fn a_bookmark_opens_its_address_and_is_found_by_title_or_address() {
        let mark = wheel_proto::BookmarkInfo { title: "Portal".into(), url: "https://proto.test/".into(), origin: wheel_proto::SettingOrigin::Machine };
        let items = bookmarks(&[mark]);
        assert_eq!((items[0].url(), items[0].tile().name(), items[0].has_title()), (Some("https://proto.test/"), "browser", true));
        assert_eq!([rank(&items, "portal").len(), rank(&items, "proto.te").len(), rank(&items, "zzz").len()], [1, 1, 0]);
    }

    #[test]
    fn the_list_at_rest_puts_plugin_panes_then_artifacts_by_name_project_first() {
        use wheel_proto::{ArtifactInfo, ArtifactScope};
        let art = |name: &str, scope| serde_json::from_value::<ArtifactInfo>(serde_json::json!({"name": name, "title": name, "scope": scope, "dir": "/a", "entry": "index.html"})).unwrap();
        let (groups, artifacts) = listed(&[], &[art("b", ArtifactScope::Project), art("a", ArtifactScope::Machine), art("a", ArtifactScope::Project)]);
        assert!(groups.is_empty());
        assert_eq!(artifacts.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["artifact:project/a", "artifact:machine/a", "artifact:project/b"]);
        let found = builtins(&[]);
        assert_eq!(found.iter().map(|(i, _)| i.id.as_str()).collect::<Vec<_>>(), ["terminal", "browser", "files"]);
    }
}
