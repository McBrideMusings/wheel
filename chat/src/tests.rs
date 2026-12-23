//! The shared cases in `clients/shared/chat-layout.json`, which WheelKit's tests also run.

use std::collections::HashMap;

use serde::Deserialize;

use super::*;
use crate::edits::{TurnEditedFile, card};
use crate::layout::layout_from_settings;
use crate::words::{tool_row_words, work_entries};

#[derive(Deserialize)]
struct Cases {
    layouts: Vec<LayoutCase>,
    tool_rows: Vec<ToolRowCase>,
    work_entries: Vec<WorkEntriesCase>,
    edits_folds: Vec<FoldCase>,
    elapsed: Vec<(f64, String)>,
    clock: Vec<(f64, String)>,
}

#[derive(Deserialize)]
struct LayoutCase {
    name: String,
    settings: HashMap<String, String>,
    #[serde(default)]
    busy: bool,
    #[serde(default = "default_now")]
    now: f64,
    rows: Vec<ChatRow>,
    lines: Vec<ChatLine>,
}

fn default_now() -> f64 {
    200.0
}

#[derive(Deserialize)]
struct ToolRowCase {
    title: String,
    kind: String,
    status: String,
    content: Vec<ToolPart>,
    #[serde(default)]
    detail: Option<String>,
    expect: ToolRowExpect,
}

#[derive(Deserialize, Debug, PartialEq)]
struct ToolRowExpect {
    symbol: String,
    label: String,
    added: Option<u32>,
    removed: Option<u32>,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct WorkEntriesCase {
    kinds: Vec<Option<String>>,
    expect: Vec<EntryExpect>,
}

#[derive(Deserialize, Debug, PartialEq)]
struct EntryExpect {
    kind: Option<String>,
    rows: Vec<u32>,
    words: String,
}

#[derive(Deserialize)]
struct FoldCase {
    files: u32,
    shown: u32,
    all: bool,
    expect: FoldExpect,
}

#[derive(Deserialize, Debug, PartialEq)]
struct FoldExpect {
    title: String,
    listed: u32,
    rest: Option<RestExpect>,
    show_fewer: bool,
}

#[derive(Deserialize, Debug, PartialEq)]
struct RestExpect {
    count: u32,
    added: u32,
    removed: u32,
    words: String,
}

fn cases() -> Cases {
    serde_json::from_str(include_str!("../../clients/shared/chat-layout.json")).unwrap()
}

#[test]
fn every_layout_case_gives_its_lines() {
    for case in cases().layouts {
        let layout = layout_from_settings(case.settings);
        assert_eq!(chat_lines(case.rows, layout, case.busy, case.now), case.lines, "{}", case.name);
    }
}

#[test]
fn every_tool_row_reads_as_its_case() {
    for case in cases().tool_rows {
        let w = tool_row_words(case.title.clone(), case.kind, case.status, case.content, case.detail);
        let got = ToolRowExpect {
            symbol: w.symbol,
            label: w.label,
            added: w.counts.map(|c| c.added),
            removed: w.counts.map(|c| c.removed),
            reason: w.reason,
        };
        assert_eq!(got, case.expect, "{}", case.title);
    }
}

#[test]
fn work_entries_fold_runs_of_one_kind() {
    for case in cases().work_entries {
        let rows = case
            .kinds
            .iter()
            .enumerate()
            .map(|(i, kind)| ChatRow {
                id: i as i64,
                kind: match kind {
                    Some(kind) => RowKind::Tool { title: "t".into(), kind: kind.clone(), status: "completed".into(), content: vec![], detail: None },
                    None => RowKind::Thought,
                },
                started: None,
                ended: None,
                open: false,
                turn_done: false,
                turn_ended: None,
                turn_stopped: false,
            })
            .collect();
        let got: Vec<EntryExpect> =
            work_entries(rows).into_iter().map(|e| EntryExpect { kind: e.kind, rows: e.rows, words: e.words }).collect();
        assert_eq!(got, case.expect, "{:?}", case.kinds);
    }
}

#[test]
fn the_edits_card_folds_past_the_shown_files() {
    for case in cases().edits_folds {
        let files = (1..=case.files)
            .map(|i| TurnEditedFile { path: format!("f{i}.go"), added: 2, removed: 1, changes: vec![] })
            .collect();
        let c = card(files, case.shown, case.all);
        let got = FoldExpect {
            title: c.title,
            listed: c.listed,
            rest: c.rest.map(|r| RestExpect { count: r.count, added: r.added, removed: r.removed, words: r.words }),
            show_fewer: c.show_fewer,
        };
        assert_eq!(got, case.expect, "{} files, {} shown", case.files, case.shown);
    }
}

#[test]
fn durations_read_as_their_cases() {
    let cases = cases();
    for (seconds, words) in cases.elapsed {
        assert_eq!(format_elapsed(seconds), words);
    }
    for (seconds, words) in cases.clock {
        assert_eq!(format_clock(seconds), words);
    }
}

#[test]
fn an_edited_file_lists_its_changed_lines_in_file_order() {
    let lines = edits::changes(Some("one\ntwo\n"), "one\nTWO\nthree\n");
    let got: Vec<(&str, bool)> = lines.iter().map(|l| (l.text.as_str(), l.added)).collect();
    assert_eq!(got, [("two", false), ("TWO", true), ("three", true)]);
    assert_eq!(line_counts(None, "a\nb\n"), LineCounts { added: 2, removed: 0 });
}

#[test]
fn an_event_reads_as_its_kind_and_other_text_as_nothing() {
    assert_eq!(event_kind(r#"{"kind":"text","text":"hi"}"#.into()).as_deref(), Some("text"));
    assert_eq!(event_kind("not json".into()), None);
}

#[test]
fn the_gaps_grow_with_the_density() {
    assert_eq!(metrics::chat_gaps(Density::Comfortable), ChatGaps { turn: 24.0, reply: 12.0, part: 8.0 });
    assert_eq!(metrics::line_spacing(14.0, 1.625), 14.0 * (1.625 - 1.2));
    assert_eq!(metrics::line_spacing(14.0, 1.0), 0.0);
}

#[test]
fn two_running_tasks_have_rows_and_the_rest_are_counted() {
    assert_eq!(crate::task_rows_more(0), None);
    assert_eq!(crate::task_rows_more(2), None);
    assert_eq!(crate::task_rows_more(5).as_deref(), Some("3 more"));
}
