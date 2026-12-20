//! The agent cards both apps list: grouped under a heading per state, most in need first, each with
//! its title and where it runs.

/// What an agent is doing, in the order its group is listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CardState {
    NeedsYou,
    Stopped,
    Working,
    Done,
    Idle,
}

impl CardState {
    pub const ALL: [CardState; 5] = [Self::NeedsYou, Self::Stopped, Self::Working, Self::Done, Self::Idle];
    pub fn heading(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Stopped => "Stopped",
            Self::Working => "Working",
            Self::Done => "Done",
            Self::Idle => "Idle",
        }
    }
}

/// What a card shows at its right, drawn by each app: the request button while it waits, three
/// moving dots while it works, a green dot once it is done, nothing otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CardMark {
    None,
    Request,
    WorkingDots,
    DoneDot,
}

#[uniffi::export]
pub fn card_mark(state: CardState) -> CardMark {
    match state {
        CardState::NeedsYou => CardMark::Request,
        CardState::Working => CardMark::WorkingDots,
        CardState::Done => CardMark::DoneDot,
        CardState::Stopped | CardState::Idle => CardMark::None,
    }
}

/// `CardState::heading` for the iPhone.
#[uniffi::export]
pub fn card_heading(state: CardState) -> String {
    state.heading().to_owned()
}

/// One agent as an app knows it. `machine` is empty when there is only one to name.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AgentEntry {
    pub id: String,
    pub title: String,
    pub space: String,
    pub machine: String,
    pub state: CardState,
}

/// What a card reads: `subtitle` is the space, then the machine when there is one to name.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AgentCard {
    pub id: String,
    pub title: String,
    pub subtitle: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AgentGroup {
    pub state: CardState,
    pub heading: String,
    pub cards: Vec<AgentCard>,
}

/// `agents` grouped by state in the order of `CardState`, each group in the order given; a state
/// with no agent has no group.
#[uniffi::export]
pub fn agent_groups(agents: Vec<AgentEntry>) -> Vec<AgentGroup> {
    CardState::ALL
        .into_iter()
        .filter_map(|state| {
            let cards: Vec<AgentCard> = agents
                .iter()
                .filter(|a| a.state == state)
                .map(|a| AgentCard {
                    id: a.id.clone(),
                    title: a.title.clone(),
                    subtitle: [a.space.as_str(), a.machine.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · "),
                })
                .collect();
            (!cards.is_empty()).then(|| AgentGroup { state, heading: state.heading().to_owned(), cards })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, state: CardState, machine: &str) -> AgentEntry {
        AgentEntry { id: id.into(), title: id.into(), space: "wheel".into(), machine: machine.into(), state }
    }

    #[test]
    fn a_working_card_has_dots_and_a_done_one_a_green_dot() {
        let marks: Vec<CardMark> = CardState::ALL.iter().map(|s| card_mark(*s)).collect();
        assert_eq!(marks, [CardMark::Request, CardMark::None, CardMark::WorkingDots, CardMark::DoneDot, CardMark::None]);
    }

    #[test]
    fn groups_follow_need_keep_order_and_name_the_machine_only_when_given() {
        let groups = agent_groups(vec![entry("a", CardState::Idle, ""), entry("b", CardState::Working, "dev"), entry("c", CardState::NeedsYou, ""), entry("d", CardState::Working, "")]);
        assert_eq!(groups.iter().map(|g| g.heading.as_str()).collect::<Vec<_>>(), ["Needs you", "Working", "Idle"]);
        assert_eq!(groups[1].cards.iter().map(|c| (c.id.as_str(), c.subtitle.as_str())).collect::<Vec<_>>(), [("b", "wheel · dev"), ("d", "wheel")]);
    }
}
