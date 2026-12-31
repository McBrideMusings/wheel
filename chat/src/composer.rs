//! The command list an agent chat's composer opens at its harness's prefix: what it offers, when it
//! is open, how it ranks and what a pick leaves. Which row is highlighted is each app's own.

/// One command the list offers: its name without the prefix and what it does, when known.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Command {
    pub name: String,
    pub description: String,
}

/// The character that starts a command in a harness's composer: `/` for Claude, `$` for Codex.
/// None for a harness with no command syntax Wheel knows.
pub fn prefix(harness: &str) -> Option<char> {
    match harness {
        "claude" => Some('/'),
        "codex" => Some('$'),
        _ => None,
    }
}

/// Where the command being typed starts in `draft`: the last `prefix` that opens the draft or
/// follows whitespace, when no whitespace comes after it. None once the name is finished or the
/// draft ends in no such word.
fn command_start(draft: &str, prefix: char) -> Option<usize> {
    let word = draft.char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8());
    draft[word..].starts_with(prefix).then_some(word)
}

/// The query when `draft` ends in a command being typed (see `command_start`).
pub fn query(draft: &str, prefix: char) -> Option<&str> {
    command_start(draft, prefix).map(|at| &draft[at + prefix.len_utf8()..])
}

/// The commands the list offers for `harness`. Claude's are the ones its session says it accepts
/// (`accepted_names`, from `agent_commands`), described from the skills in its home; none until the
/// session has said. Every other harness offers the skills in its home.
pub fn offered(harness: &str, skills: &[Command], accepted_names: Option<&[String]>) -> Vec<Command> {
    if harness != "claude" {
        return skills.to_vec();
    }
    let mut names: Vec<&String> = accepted_names.unwrap_or_default().iter().collect();
    names.sort();
    names.dedup();
    names.into_iter().map(|n| skills.iter().find(|s| &s.name == n).cloned().unwrap_or_else(|| Command { name: n.clone(), description: String::new() })).collect()
}

/// The commands `query` matches, best first. Every query letter must appear in a name in order:
/// a name that starts with the query, then one that contains it, then a looser in-order match
/// with fewer letters between; a description containing the query matches last. An empty query
/// lists every command by name.
pub fn rank(query: &str, commands: &[Command]) -> Vec<Command> {
    let q = query.to_lowercase();
    let mut scored: Vec<(usize, &Command)> = commands.iter().filter_map(|c| {
        let name = c.name.to_lowercase();
        let score = if q.is_empty() || name.starts_with(&q) {
            0
        } else if name.contains(&q) {
            1
        } else if let Some(gaps) = gaps(&q, &name) {
            2 + gaps
        } else if c.description.to_lowercase().contains(&q) {
            1000
        } else {
            return None;
        };
        Some((score, c))
    }).collect();
    scored.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
    scored.into_iter().map(|(_, c)| c.clone()).collect()
}

/// How many letters of `name` sit between the first and last matched letter beyond the query's
/// own, when every letter of `q` appears in order; none when one does not.
fn gaps(q: &str, name: &str) -> Option<usize> {
    let chars: Vec<char> = name.chars().collect();
    let (mut at, mut first, mut last) = (0, None, 0);
    for ch in q.chars() {
        let hit = at + chars[at..].iter().position(|c| *c == ch)?;
        first.get_or_insert(hit);
        last = hit;
        at = hit + 1;
    }
    Some(first.map_or(0, |f| last + 1 - f - q.chars().count()))
}

/// The draft a command picked from the list leaves: the typed command word replaced by the
/// prefix, the name and a space, the text before it kept.
pub fn accepted(draft: &str, prefix: char, command: &Command) -> String {
    let at = command_start(draft, prefix).unwrap_or(draft.len());
    format!("{}{prefix}{} ", &draft[..at], command.name)
}

/// The rows the list shows for `draft`, for the iPhone: empty when the draft ends in no command.
#[uniffi::export]
pub fn command_matches(harness: String, draft: String, skills: Vec<Command>, accepted_names: Option<Vec<String>>) -> Vec<Command> {
    match prefix(&harness).and_then(|p| query(&draft, p)) {
        Some(q) => rank(q, &offered(&harness, &skills, accepted_names.as_deref())),
        None => vec![],
    }
}

/// Whether `draft` ends in a command being typed, asked before the skills are handed across.
#[uniffi::export]
pub fn command_typed(harness: String, draft: String) -> bool {
    prefix(&harness).and_then(|p| query(&draft, p)).is_some()
}

/// `prefix`, for the iPhone.
#[uniffi::export]
pub fn command_prefix(harness: String) -> Option<String> {
    prefix(&harness).map(String::from)
}

/// `accepted`, for the iPhone.
#[uniffi::export]
pub fn command_accepted(harness: String, draft: String, command: Command) -> String {
    prefix(&harness).map(|p| accepted(&draft, p, &command)).unwrap_or(draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(names: &[&str]) -> Vec<Command> {
        names.iter().map(|n| Command { name: (*n).into(), description: String::new() }).collect()
    }

    fn names(list: &[Command]) -> Vec<&str> {
        list.iter().map(|c| c.name.as_str()).collect()
    }

    #[test]
    fn the_prefix_opens_the_list_until_a_space_ends_the_name() {
        assert_eq!(query("/", '/'), Some(""));
        assert_eq!(query("/co", '/'), Some("co"));
        assert_eq!(query("/compact now", '/'), None);
        assert_eq!(query("hello", '/'), None);
        assert_eq!(query("run the /co", '/'), Some("co"));
        assert_eq!(query("run\n/", '/'), Some(""));
        assert_eq!(query("run the /compact ", '/'), None);
        assert_eq!(query("a/b", '/'), None, "a slash inside a word opens nothing");
        assert_eq!(prefix("claude"), Some('/'));
        assert_eq!(prefix("codex"), Some('$'));
        assert_eq!(prefix("pi"), None);
        assert!(!command_typed("w12".into(), "/".into()), "an agent's id is no harness");
        assert_eq!(command_accepted("claude".into(), "run the /co".into(), commands(&["compact"])[0].clone()), "run the /compact ");
    }

    #[test]
    fn ranking_puts_a_prefix_first_then_containment_then_in_order_letters_then_descriptions() {
        let mut list = commands(&["review", "compact", "clear", "recompile", "cxt"]);
        list.push(Command { name: "zz".into(), description: "compact the context".into() });
        assert_eq!(names(&rank("", &list)), ["clear", "compact", "cxt", "recompile", "review", "zz"]);
        assert_eq!(names(&rank("comp", &list)), ["compact", "recompile", "zz"]);
        assert_eq!(names(&rank("ct", &list)), ["compact", "cxt", "zz"]);
        assert_eq!(names(&rank("CL", &list)), ["clear", "recompile"], "case is ignored, and c…l in order matches");
        assert!(rank("q", &list).is_empty());
    }

    #[test]
    fn claude_offers_the_commands_its_session_accepts_described_from_its_skills() {
        let skills = vec![Command { name: "review".into(), description: "Review the diff".into() }, Command { name: "deploy".into(), description: "ship".into() }];
        let said = vec!["review".to_owned(), "clear".to_owned(), "compact".to_owned()];
        let offered_claude = offered("claude", &skills, Some(&said));
        assert_eq!(names(&offered_claude), ["clear", "compact", "review"]);
        assert_eq!(offered_claude[2].description, "Review the diff");
        assert!(offered("claude", &skills, None).is_empty(), "nothing until the session says what it accepts");
        assert_eq!(names(&offered("codex", &skills, None)), ["review", "deploy"]);
        assert_eq!(names(&command_matches("codex".into(), "use $dep".into(), skills, None)), ["deploy"]);
    }
}
