//! The subagents an agent has out, as both apps list them: each one's name, whether it still works
//! and how long it took, and the one line that stands for the list where there is no room for it.

/// A task of the footer as the list reads it: a running subagent, or one that ended.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SubagentTask {
    pub id: String,
    pub name: String,
    pub started_ms: u64,
    /// None while it works.
    pub ended_ms: Option<u64>,
    /// It ended without finishing: it failed or was stopped.
    pub failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SubagentState {
    Working,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SubagentRow {
    pub id: String,
    pub name: String,
    pub state: SubagentState,
    /// `1:05`: how long it has worked, or took.
    pub time: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Subagents {
    /// In the order they started.
    pub rows: Vec<SubagentRow>,
    /// The latest one still working, or once none works, the last that ended.
    pub current: String,
    /// Working while any works, then failed if any failed.
    pub state: SubagentState,
    /// `2 of 3 done`.
    pub count: String,
}

/// The subagents at `now_ms`: every one working, every one that ended since `asked_ms`, when the
/// person's last message was sent, and the ended ones that overlapped with those, directly or
/// through another. A finished one so stays listed until the person's next message starts.
#[uniffi::export]
pub fn subagents(tasks: Vec<SubagentTask>, asked_ms: Option<u64>, now_ms: u64) -> Option<Subagents> {
    let recent = |t: &SubagentTask| t.ended_ms.is_none_or(|end| asked_ms.is_some_and(|asked| end >= asked));
    let (mut listed, mut ended): (Vec<_>, Vec<_>) = tasks.into_iter().partition(recent);
    let mut from = listed.iter().map(|t| t.started_ms).min()?;
    // One started again is listed as working, not twice.
    let working: Vec<String> = listed.iter().filter(|t| t.ended_ms.is_none()).map(|t| t.id.clone()).collect();
    listed.retain(|t| t.ended_ms.is_none() || !working.contains(&t.id));
    ended.retain(|t| !working.contains(&t.id));
    ended.sort_by_key(|t| std::cmp::Reverse(t.ended_ms));
    for t in ended {
        if t.ended_ms.is_some_and(|end| end >= from) {
            from = from.min(t.started_ms);
            listed.push(t);
        }
    }
    listed.sort_by(|a, b| (a.started_ms, &a.id).cmp(&(b.started_ms, &b.id)));
    let last = listed.iter().rev().find(|t| t.ended_ms.is_none()).or_else(|| listed.iter().max_by_key(|t| t.ended_ms))?;
    let current = described(&last.name);
    let rows: Vec<SubagentRow> = listed
        .into_iter()
        .map(|t| {
            let state = match (t.ended_ms, t.failed) {
                (None, _) => SubagentState::Working,
                (_, true) => SubagentState::Failed,
                _ => SubagentState::Done,
            };
            let seconds = t.ended_ms.unwrap_or(now_ms).saturating_sub(t.started_ms) / 1000;
            SubagentRow { id: t.id, name: described(&t.name), state, time: clock(seconds) }
        })
        .collect();
    let state = [SubagentState::Working, SubagentState::Failed].into_iter().find(|s| rows.iter().any(|r| r.state == *s)).unwrap_or(SubagentState::Done);
    let done = rows.iter().filter(|r| r.state != SubagentState::Working).count();
    Some(Subagents { current, state, count: format!("{done} of {} done", rows.len()), rows })
}

/// What a subagent was asked to do, without the type of agent wheeld writes before it.
fn described(name: &str) -> String {
    match name.split_once(": ") {
        Some((kind, words)) if !kind.contains(' ') && !words.trim().is_empty() => words.trim().to_owned(),
        _ => name.to_owned(),
    }
}

fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, started: u64, ended: Option<u64>) -> SubagentTask {
        SubagentTask { id: id.into(), name: format!("general-purpose: Task {id}"), started_ms: started * 1000, ended_ms: ended.map(|e| e * 1000), failed: false }
    }

    #[test]
    fn it_lists_the_ones_working_and_the_ended_ones_that_ran_beside_them() {
        // `a` ran beside `b`, which ran beside `c`; `old` ended before any of them started.
        let list = subagents(vec![task("c", 50, None), task("b", 20, Some(60)), task("a", 10, Some(30)), task("old", 0, Some(5)), task("c", 12, Some(40))], None, 115_000).unwrap();
        let rows: Vec<_> = list.rows.iter().map(|r| (r.id.as_str(), r.state, r.time.as_str())).collect();
        assert_eq!(rows, [("a", SubagentState::Done, "0:20"), ("b", SubagentState::Done, "0:40"), ("c", SubagentState::Working, "1:05")]);
        assert_eq!((list.current.as_str(), list.count.as_str()), ("Task c", "2 of 3 done"));
    }

    #[test]
    fn finished_ones_stay_until_the_persons_next_message_starts() {
        let failed = SubagentTask { failed: true, ..task("b", 4, Some(20)) };
        let tasks = vec![task("a", 3, Some(30)), failed, task("old", 0, Some(1))];
        let list = subagents(tasks.clone(), Some(2_000), 90_000).unwrap();
        assert_eq!(list.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!((list.current.as_str(), list.count.as_str(), list.state), ("Task a", "2 of 2 done", SubagentState::Failed));
        assert_eq!(subagents(tasks.clone(), Some(40_000), 90_000), None);
        // Replayed history has no time for the message, and lists none of them.
        assert_eq!(subagents(tasks, None, 90_000), None);
        assert_eq!(subagents(vec![], Some(0), 0), None);
        // One started again since the message is listed once, working.
        let again = subagents(vec![task("a", 50, None), task("a", 3, Some(30))], Some(2_000), 90_000).unwrap();
        assert_eq!((again.count.as_str(), again.state), ("0 of 1 done", SubagentState::Working));
    }

    #[test]
    fn a_name_loses_only_the_type_of_agent() {
        assert_eq!(described("Explore: Find callers"), "Find callers");
        assert_eq!(described("Fix the bug: it crashes"), "Fix the bug: it crashes");
        let failed = SubagentTask { failed: true, ..task("f", 1, Some(4)) };
        let list = subagents(vec![failed, task("w", 2, None)], None, 9_000).unwrap();
        assert_eq!((list.rows[0].state, list.count.as_str()), (SubagentState::Failed, "1 of 2 done"));
    }
}
