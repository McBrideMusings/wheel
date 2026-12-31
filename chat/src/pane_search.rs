//! Ranks panes for typed words. Each word must be found, in any order, in one of a pane's fields; a pane ranks by the
//! least specific field any word needed. This space's panes list first; the other spaces follow
//! in sidebar order, and inside a space a pane whose own name holds the words lists before one
//! that only matches through its space. The cases live in
//! `clients/shared/pane-search-ranker.json`.
use serde::Deserialize;

/// Where a word was found. The order is the rank: earlier fields list first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    PaneName,
    SpaceName,
    SessionName,
    Machine,
    Folder,
    Id,
}

/// One pane, as the words are matched against it.
#[derive(Clone, Debug, Default)]
pub struct Subject<'a> {
    pub pane_name: &'a str,
    pub space_name: &'a str,
    /// The named group of spaces the pane's space is in (ADR-0021).
    pub session_name: &'a str,
    pub machine: &'a str,
    pub folder: &'a str,
    /// What names the pane to a program: its id, its agent's id, the program it runs.
    pub ids: &'a [&'a str],
    /// The pane is in the space the person is typing from.
    pub here: bool,
    /// Where the pane's space sits in the sidebar: its position among every session's spaces in order.
    pub order: usize,
    /// When the pane last did something, in ms; 0 when unknown.
    pub active_ms: u64,
}

/// A pane the words kept: its index in the input and the field the least specific word needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub field: Field,
}

impl Subject<'_> {
    fn has(&self, field: Field, word: &str) -> bool {
        let found = |text: &str| text.to_lowercase().contains(word);
        match field {
            Field::PaneName => found(self.pane_name),
            Field::SpaceName => found(self.space_name),
            Field::SessionName => found(self.session_name),
            Field::Machine => found(self.machine),
            Field::Folder => found(self.folder),
            Field::Id => self.ids.iter().any(|id| found(id)),
        }
    }

    /// The first field that holds `word` (already lowercased), if any.
    fn field_of(&self, word: &str) -> Option<Field> {
        [Field::PaneName, Field::SpaceName, Field::SessionName, Field::Machine, Field::Folder, Field::Id].into_iter().find(|f| self.has(*f, word))
    }
}

/// The field the least specific word of `query` needed, or None when a word is found nowhere.
pub fn matched(subject: &Subject, query: &str) -> Option<Field> {
    let fields: Option<Vec<Field>> = query.split_whitespace().map(|w| subject.field_of(&w.to_lowercase())).collect();
    fields.and_then(|f| f.into_iter().max())
}

/// The panes `query` keeps, best first: this space's before another's, then the sidebar order of
/// the pane's space, then by field, then the most recently active, then by pane name. Case is ignored. An empty query keeps nothing.
pub fn rank(subjects: &[Subject], query: &str) -> Vec<Hit> {
    let mut hits: Vec<Hit> = subjects.iter().enumerate().filter_map(|(index, s)| matched(s, query).map(|field| Hit { index, field })).collect();
    hits.sort_by(|a, b| {
        let (sa, sb) = (&subjects[a.index], &subjects[b.index]);
        sb.here
            .cmp(&sa.here)
            .then(sa.order.cmp(&sb.order))
            .then(a.field.cmp(&b.field))
            .then(sb.active_ms.cmp(&sa.active_ms))
            .then_with(|| sa.pane_name.to_lowercase().cmp(&sb.pane_name.to_lowercase()))
            .then(a.index.cmp(&b.index))
    });
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Pane {
        id: String,
        pane_name: String,
        space_name: String,
        session_name: String,
        machine: String,
        folder: String,
        ids: Vec<String>,
        #[serde(default)]
        here: bool,
        #[serde(default)]
        order: usize,
        #[serde(default)]
        active_ms: u64,
    }
    #[derive(Deserialize)]
    struct Fixture {
        panes: Vec<Pane>,
        cases: Vec<Case>,
    }
    #[derive(Deserialize)]
    struct Case {
        query: String,
        expect: Vec<(String, Field)>,
    }

    fn run(fixture: &Fixture, query: &str) -> Vec<(String, Field)> {
        let ids: Vec<Vec<&str>> = fixture.panes.iter().map(|p| p.ids.iter().map(String::as_str).collect()).collect();
        let subjects: Vec<Subject> = fixture
            .panes
            .iter()
            .zip(&ids)
            .map(|(p, ids)| Subject { pane_name: &p.pane_name, space_name: &p.space_name, session_name: &p.session_name, machine: &p.machine, folder: &p.folder, ids, here: p.here, order: p.order, active_ms: p.active_ms })
            .collect();
        rank(&subjects, query).into_iter().map(|h| (fixture.panes[h.index].id.clone(), h.field)).collect()
    }

    #[test]
    fn the_shared_fixture_ranks_as_written() {
        let fixture: Fixture = serde_json::from_str(include_str!("../../clients/shared/pane-search-ranker.json")).unwrap();
        for case in &fixture.cases {
            assert_eq!(run(&fixture, &case.query), case.expect, "query {:?}", case.query);
        }
    }

    #[test]
    fn an_empty_query_keeps_nothing() {
        let fixture: Fixture = serde_json::from_str(include_str!("../../clients/shared/pane-search-ranker.json")).unwrap();
        assert!(run(&fixture, "  ").is_empty());
    }

    #[test]
    fn the_more_recent_pane_lists_first_within_a_rank() {
        let ids: [&str; 0] = [];
        let a = Subject { pane_name: "alpha", space_name: "s", active_ms: 1, ids: &ids, ..Default::default() };
        let b = Subject { pane_name: "beta", space_name: "s", active_ms: 9, ids: &ids, ..Default::default() };
        let hits = rank(&[a, b], "s");
        assert_eq!(hits.iter().map(|h| h.index).collect::<Vec<_>>(), [1, 0]);
    }
}
