//! The steps an agent lists for its work (`agent_steps`): one command every harness's agent can run,
//! whose list goes out as the `plan` event a harness with a list of its own sends. wheeld holds the
//! list in the agent's footer and saves it with the pane, so a restart keeps it.
use wheel_proto::{PlanItem, StepsChange};

use crate::server::AppState;

/// The most steps a list holds.
const STEPS_MAX: usize = 50;

impl AppState {
    /// Apply `change` to the steps of the agent `target` names, or only read them; answers the
    /// agent's name and the list as it now is.
    pub(crate) fn agent_steps(&self, target: &str, change: Option<StepsChange>) -> Result<(String, Vec<PlanItem>), String> {
        let agent = self.resolve_agent(target)?.agent;
        let entries = match change {
            None => agent.steps(),
            Some(change) => {
                let entries = agent.change_steps(|now| changed(now, change))?;
                self.conversations_changed();
                entries
            }
        };
        Ok((agent.name.clone(), entries))
    }
}

/// The list `change` makes of `now`.
fn changed(mut now: Vec<PlanItem>, change: StepsChange) -> Result<Vec<PlanItem>, String> {
    if matches!(change, StepsChange::Next | StepsChange::Done) && now.is_empty() {
        return Err("no steps are set; name them first".into());
    }
    match change {
        StepsChange::Set { steps, at } => {
            if steps.is_empty() || steps.len() > STEPS_MAX {
                return Err(format!("a list holds 1 to {STEPS_MAX} steps, not {}", steps.len()));
            }
            if at == 0 || at > steps.len() {
                return Err(format!("no step {at}; the list has {}", steps.len()));
            }
            // A row shows one line, so a step is one.
            let steps: Vec<String> = steps.iter().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
            if steps.iter().any(String::is_empty) {
                return Err("a step has no words".into());
            }
            Ok(steps
                .into_iter()
                .enumerate()
                .map(|(i, content)| {
                    let status = match (i + 1).cmp(&at) {
                        std::cmp::Ordering::Less => "completed",
                        std::cmp::Ordering::Equal => "in_progress",
                        std::cmp::Ordering::Greater => "pending",
                    };
                    PlanItem { content, status: status.into() }
                })
                .collect())
        }
        StepsChange::Next => {
            for step in now.iter_mut().filter(|s| s.status == "in_progress") {
                step.status = "completed".into();
            }
            if let Some(next) = now.iter_mut().find(|s| s.status != "completed") {
                next.status = "in_progress".into();
            }
            Ok(now)
        }
        StepsChange::Done => {
            for step in &mut now {
                step.status = "completed".into();
            }
            Ok(now)
        }
        StepsChange::Clear => Ok(vec![]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(steps: &[&str], at: usize) -> Result<Vec<PlanItem>, String> {
        changed(vec![], StepsChange::Set { steps: steps.iter().map(|s| s.to_string()).collect(), at })
    }

    /// One letter a step: `x` done, `>` in progress, `.` not started.
    fn states(list: &[PlanItem]) -> String {
        list.iter().map(|s| match s.status.as_str() { "completed" => 'x', "in_progress" => '>', _ => '.' }).collect()
    }

    #[test]
    fn a_list_starts_at_a_step_and_moves_through_to_the_end() {
        let list = set(&["read", " build\n it ", "test"], 2).unwrap();
        assert_eq!((states(&list).as_str(), list[1].content.as_str()), ("x>.", "build it"));
        let list = changed(list, StepsChange::Next).unwrap();
        assert_eq!(states(&list), "xx>");
        let list = changed(list, StepsChange::Next).unwrap();
        assert_eq!(states(&list), "xxx");
        assert_eq!(states(&changed(list.clone(), StepsChange::Next).unwrap()), "xxx");
        assert_eq!(changed(list, StepsChange::Clear).unwrap(), vec![]);
        assert_eq!(states(&changed(set(&["a", "b"], 1).unwrap(), StepsChange::Done).unwrap()), "xx");
    }

    #[test]
    fn a_list_no_row_could_show_is_refused() {
        assert_eq!(set(&["a", " "], 1).unwrap_err(), "a step has no words");
        assert_eq!(set(&["a"], 2).unwrap_err(), "no step 2; the list has 1");
        assert_eq!(set(&["a"], 0).unwrap_err(), "no step 0; the list has 1");
        assert_eq!(set(&[], 1).unwrap_err(), "a list holds 1 to 50 steps, not 0");
        assert!(set(&["a"; 51], 1).is_err());
        assert_eq!(changed(vec![], StepsChange::Next).unwrap_err(), "no steps are set; name them first");
        assert!(changed(vec![], StepsChange::Done).is_err());
    }
}
