//! The steps an agent set for its work, as both apps pin them above the composer: how many are
//! done, the one it is on and the next, or every step while the list is open.

/// A step as the agent's `plan` event gives it: `completed`, `in_progress`, or anything else for
/// one not started.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct StepEntry {
    pub text: String,
    pub status: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum StepMark {
    Done,
    /// The step the agent is on, while its turn runs.
    Working,
    /// The step the agent is on, while no turn runs.
    Paused,
    Waiting,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct StepRow {
    pub text: String,
    pub mark: StepMark,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct StepList {
    /// What an app keeps when the person opens the list, which shows open while this still equals
    /// it: the steps, and whether all are done. So a finished list folds, and so does a new one.
    pub key: String,
    /// `3 of 6 done`.
    pub count: String,
    /// The mark before the count: a tick once a step is done.
    pub mark: StepMark,
    /// The last step, which the one line of a finished list names; none while steps are left.
    pub finished: Option<String>,
    /// Every step, in order: what the open list shows.
    pub rows: Vec<StepRow>,
    /// The step the agent is on and the next one not done: what the folded list shows. Empty once
    /// every step is done.
    pub folded: Vec<StepRow>,
}

/// The list for `entries`, or none when there are none. wheeld decides when a list goes.
#[uniffi::export]
pub fn step_list(entries: Vec<StepEntry>, turn_running: bool) -> Option<StepList> {
    let last = entries.last()?.text.clone();
    let done = entries.iter().filter(|e| e.status == "completed").count();
    let finished = done == entries.len();
    let count = format!("{done} of {} done", entries.len());
    let key = entries.iter().map(|e| e.text.as_str()).chain([if finished { "done" } else { "left" }]).collect::<Vec<_>>().join("\n");
    let rows: Vec<StepRow> = entries
        .into_iter()
        .map(|e| {
            let mark = match e.status.as_str() {
                "completed" => StepMark::Done,
                "in_progress" if turn_running => StepMark::Working,
                "in_progress" => StepMark::Paused,
                _ => StepMark::Waiting,
            };
            StepRow { text: e.text, mark }
        })
        .collect();
    let on = rows.iter().position(|r| matches!(r.mark, StepMark::Working | StepMark::Paused)).or_else(|| rows.iter().position(|r| r.mark != StepMark::Done));
    let folded = on.map_or_else(Vec::new, |on| rows[on..].iter().filter(|r| r.mark != StepMark::Done).take(2).cloned().collect());
    Some(StepList { key, count, mark: if done > 0 { StepMark::Done } else { StepMark::Waiting }, finished: finished.then_some(last), rows, folded })
}

/// The rows under the count: every step while the list is `open`, else the folded ones.
pub fn step_rows(list: &StepList, open: bool) -> Vec<StepRow> {
    if open { list.rows.clone() } else { list.folded.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use StepMark::*;

    /// One letter a step: `x` done, `>` in progress, `.` not started.
    fn entries(states: &str) -> Vec<StepEntry> {
        states
            .chars()
            .enumerate()
            .map(|(i, c)| StepEntry { text: format!("s{}", i + 1), status: match c { 'x' => "completed", '>' => "in_progress", _ => "pending" }.into() })
            .collect()
    }

    fn folded(list: &StepList) -> Vec<(&str, StepMark)> {
        list.folded.iter().map(|r| (r.text.as_str(), r.mark)).collect()
    }

    #[test]
    fn a_folded_list_shows_the_count_the_step_it_is_on_and_the_next() {
        let list = step_list(entries("xxx>.."), true).unwrap();
        assert_eq!((list.count.as_str(), list.mark, list.finished.as_deref(), list.rows.len()), ("3 of 6 done", Done, None, 6));
        assert_eq!(folded(&list), [("s4", Working), ("s5", Waiting)]);
        assert_eq!(folded(&step_list(entries("xx>"), true).unwrap()), [("s3", Working)]);
        // Nothing done yet draws no tick, and nothing started shows the first two.
        let fresh = step_list(entries("..."), true).unwrap();
        assert_eq!((fresh.mark, folded(&fresh)), (Waiting, vec![("s1", Waiting), ("s2", Waiting)]));
        // A step done out of order is not the next one.
        assert_eq!(folded(&step_list(entries(">x."), true).unwrap()), [("s1", Working), ("s3", Waiting)]);
    }

    #[test]
    fn the_step_it_is_on_stands_still_while_no_turn_runs() {
        assert_eq!(folded(&step_list(entries("x>."), false).unwrap())[0], ("s2", Paused));
    }

    #[test]
    fn a_list_stays_open_while_its_steps_move_and_folds_once_finished_or_replaced() {
        let key = |states| step_list(entries(states), true).unwrap().key;
        assert_eq!(key("x>."), key("xx>"));
        assert_ne!(key("xx>"), key("xxx"));
        assert_ne!(key("x>."), key("x>.."));
    }

    #[test]
    fn a_finished_list_is_its_last_step() {
        let list = step_list(entries("xx"), false).unwrap();
        assert_eq!((list.count.as_str(), list.finished.as_deref(), list.folded.len()), ("2 of 2 done", Some("s2"), 0));
        assert_eq!(step_list(vec![], true), None);
    }
}
