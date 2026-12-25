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
        .split(|c: char| !(c.is_alphabetic() || c == '-' || c == '\''))
        .map(|w| w.trim_matches(['-', '\'']))
        .filter(|w| !w.is_empty())
        .all(|w| SOUNDS.contains(&w) || (while_speaking && NODS.contains(&w)))
}

#[cfg(test)]
mod tests {
    use super::is_filler;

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
