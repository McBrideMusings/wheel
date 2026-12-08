//! The logic that decides what an agent chat shows, shared by the Mac and iPhone apps (ADR-0066).
//! The Mac links this crate directly; the iPhone calls it through the Swift UniFFI generates
//! (`tools/build-chat-lib.sh`).

uniffi::setup_scaffolding!();

/// The `kind` of one agent event as wheeld sends it, or nothing when the text is not an event.
#[uniffi::export]
pub fn event_kind(json: String) -> Option<String> {
    let event: wheel_proto::AgentEvent = serde_json::from_str(&json).ok()?;
    let value = serde_json::to_value(event).ok()?;
    value["kind"].as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_reads_as_its_kind_and_other_text_as_nothing() {
        assert_eq!(
            event_kind(r#"{"kind":"text","text":"hi"}"#.into()).as_deref(),
            Some("text")
        );
        assert_eq!(event_kind("not json".into()), None);
    }
}
