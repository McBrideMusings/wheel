//! What laying out a long chat costs, counted as bytes allocated, so the machine's load cannot
//! change the answer. The iPhone lays the whole chat out again on every new call.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use wheel_chat::layout::{layout_items, standard_layout};
use wheel_chat::{ChatRow, RowKind, ToolPart};

struct Counting;

thread_local! {
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

// The default `realloc` and `alloc_zeroed` come through `alloc`, so growth is counted too.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        BYTES.with(|b| b.set(b.get() + layout.size()));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn row(rows: &mut Vec<ChatRow>, kind: RowKind) {
    let turn_done = matches!(kind, RowKind::User { .. });
    rows.push(ChatRow {
        id: rows.len() as i64,
        kind,
        started: None,
        ended: None,
        open: false,
        turn_done,
        turn_ended: None,
        turn_stopped: false,
    });
}

/// `turns` finished turns: a message, a thought, ten calls of which five edit a file of
/// `file_lines` lines, and a reply.
fn transcript(turns: usize, file_lines: usize) -> Vec<ChatRow> {
    let old: String = (0..file_lines).map(|n| format!("let line{n} = {n}\n")).collect();
    let mut rows = Vec::new();
    for turn in 0..turns {
        row(&mut rows, RowKind::User { queued: false });
        row(&mut rows, RowKind::Thought);
        for call in 0..10 {
            let content = if call % 2 == 0 {
                // A line changed at each end, so a diff has the whole file to compare.
                vec![ToolPart::Diff {
                    path: format!("f{turn}-{call}.swift"),
                    old_text: Some(old.clone()),
                    new_text: format!("// {call}\n{old}// end\n"),
                }]
            } else {
                Vec::new()
            };
            row(&mut rows, RowKind::Tool {
                title: "Edit f.swift".into(),
                kind: "edit".into(),
                status: "completed".into(),
                content,
                detail: None,
            });
        }
        row(&mut rows, RowKind::Agent);
    }
    rows
}

/// The bytes one layout of `rows` allocates.
fn cost(rows: Vec<ChatRow>, turns: usize) -> usize {
    let layout = standard_layout();
    let before = BYTES.get();
    let items = layout_items(rows, layout, false);
    let bytes = BYTES.get() - before;
    assert_eq!(items.len(), turns * 4);
    bytes
}

#[test]
fn a_layout_never_reads_through_an_edits_texts() {
    assert_eq!(cost(transcript(150, 80), 150), cost(transcript(150, 1), 150));
}

#[test]
fn a_layouts_cost_grows_no_faster_than_the_chat() {
    let short = cost(transcript(15, 80), 15);
    let long = cost(transcript(150, 80), 150);
    // Ten times the turns; the rest is room for how a growing list rounds its capacity.
    assert!(long <= short * 15, "15 turns allocate {short} bytes, 150 turns {long}");
}
