//! What both apps' voice modes decide about a turn the person spoke.

/// Sounds that carry no words.
const SOUNDS: &[&str] = &[
    "hm", "hmm", "hmmm", "mm", "mmm", "mhm", "mmhmm", "mm-hmm", "uh-huh", "uh", "uhh", "um", "umm", "uhm", "er", "erm", "ah", "ahh", "aah", "oh", "ooh", "eh", "huh", "ha", "hah",
];
/// Nods answer a question while the person is listened to, and only acknowledge a reply being read.
const NODS: &[&str] = &["yeah", "yep", "yes", "ok", "okay", "right", "sure", "cool", "nice", "uh-huh", "mhm"];

/// Whether a transcribed turn says nothing: a hum, a click heard as a syllable, or a nod over a
/// reply. Such a turn is neither sent nor stops a reply.
pub fn is_filler(text: &str, while_speaking: bool) -> bool {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '\''))
        .map(|w| w.trim_matches(['-', '\'']))
        .filter(|w| !w.is_empty())
        .all(|w| SOUNDS.contains(&w) || (while_speaking && NODS.contains(&w)))
}

/// What a turn that is only a command does, in the app, with nothing sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Stop reading aloud.
    Hold,
    /// Read what was last read once more.
    Repeat,
    /// Bring the agent's conversation forward.
    Show,
}

/// The command a transcribed turn is, when it is nothing else: the same words inside a longer
/// sentence are part of a message.
pub fn command(text: &str) -> Option<Command> {
    let lower = text.to_lowercase();
    let said = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '\''))
        .map(|w| w.trim_matches(['-', '\'']))
        .filter(|w| !w.is_empty() && !SOUNDS.contains(w))
        .collect::<Vec<_>>()
        .join(" ");
    match said.as_str() {
        "hold on" | "hold on a second" | "hold on a sec" | "hang on" | "hang on a second" | "hang on a sec" | "one second" | "one sec" => Some(Command::Hold),
        "say that again" | "say it again" | "repeat that" | "can you repeat that" | "can you say that again" => Some(Command::Repeat),
        "show me that" => Some(Command::Show),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{command, is_filler, Command};

    #[test]
    fn a_command_is_the_whole_turn() {
        assert_eq!(command("Um, hold on."), Some(Command::Hold));
        assert_eq!(command("Say that again?"), Some(Command::Repeat));
        assert_eq!(command("Show me that."), Some(Command::Show));
        assert_eq!(command("Hold on, fix the other one too."), None);
        assert_eq!(command("Wait."), None);
        assert_eq!(command("Show me that 404."), None, "a number makes it a message");
        assert!(!is_filler("42.", true));
    }

    #[test]
    fn hums_are_filler_and_nods_only_over_a_reply() {
        for text in ["", "Hmm.", "uh-huh", "Um, uh...", "  -  ", "Mm mm."] {
            assert!(is_filler(text, false), "{text}");
        }
        assert!(!is_filler("Wait, stop.", true));
        assert!(!is_filler("Hmm, try the other one.", false));
        assert!(is_filler("Yeah, okay.", true));
        assert!(!is_filler("Yeah.", false));
    }
}
