//! The views this Mac pins to the title row (ADR-0064): which, in what order, and how many fit.
//! One list for every window of the app, kept in the app's preferences; a fresh install pins Agents.

/// How many pins the row draws at most, unless the person picks another count.
pub const COUNT: usize = 3;
/// The most pins a person can ask for.
pub const MAX: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Pins {
    /// Mode ids (`agents`, `<plugin>/<view>`), first leftmost.
    pub modes: Vec<String>,
    pub count: usize,
}

impl Default for Pins {
    fn default() -> Self {
        Pins { modes: vec!["agents".into()], count: COUNT }
    }
}

impl Pins {
    /// The pins as `json` names them; what it lacks keeps its default.
    pub fn parse(text: &str) -> Self {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return Self::default() };
        let mut pins = Self::default();
        if let Some(list) = v.get("pins").and_then(|p| p.as_array()) {
            pins.modes = list.iter().filter_map(|m| m.as_str().map(str::to_owned)).collect();
        }
        if let Some(n) = v.get("count").and_then(serde_json::Value::as_u64) {
            pins.count = (n as usize).min(MAX);
        }
        pins
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({"pins": self.modes, "count": self.count})
    }
    /// The pins with `mode` moved to place `index` of the pinned list (`pinned`), or to More.
    pub fn moved(&self, mode: &str, pinned: bool, index: usize) -> Pins {
        let mut modes: Vec<String> = self.modes.iter().filter(|m| *m != mode).cloned().collect();
        if pinned {
            modes.insert(index.min(modes.len()), mode.to_owned());
        }
        Pins { modes, count: self.count }
    }
    /// The pins of `offered` the row draws, in pin order: a pin the shown space does not offer is
    /// left out there, and no more than the count.
    pub fn shown<'a>(&'a self, offered: &'a [String]) -> impl Iterator<Item = &'a String> + 'a {
        self.modes.iter().filter(|m| offered.contains(m)).take(self.count)
    }
}

impl crate::prefs::Pref for Pins {
    const FILE: &'static str = "view-pins.json";
    const WHAT: &'static str = "view pins";
    fn parse(text: &str) -> Option<Self> {
        Some(Pins::parse(text))
    }
    fn text(&self) -> String {
        self.json().to_string()
    }
}

pub type Store = crate::prefs::Store<Pins>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_install_pins_agents_and_a_pin_the_space_lacks_is_left_out() {
        assert_eq!(Pins::default(), Pins { modes: vec!["agents".into()], count: 3 });
        let pins = Pins::parse(r#"{"pins": ["board/main", "agents", "clock/main", "x/y"], "count": 2}"#);
        let offered: Vec<String> = ["agents", "clock/main", "x/y"].map(String::from).into();
        assert_eq!(pins.shown(&offered).collect::<Vec<_>>(), ["agents", "clock/main"]);
        assert_eq!(Pins::parse(r#"{"count": 40}"#).count, MAX);
        assert_eq!(Pins::parse("not json"), Pins::default());
        assert_eq!(Pins::parse(&pins.json().to_string()), pins);
    }

    #[test]
    fn a_view_moves_into_the_pins_at_a_place_and_back_to_more() {
        let pins = Pins { modes: ["agents", "board/main"].map(String::from).into(), count: 3 };
        assert_eq!(pins.moved("clock/main", true, 1).modes, ["agents", "clock/main", "board/main"]);
        assert_eq!(pins.moved("agents", true, 9).modes, ["board/main", "agents"]);
        assert_eq!(pins.moved("agents", false, 0).modes, ["board/main"]);
        assert_eq!(pins.moved("clock/main", false, 0), pins);
    }
}
