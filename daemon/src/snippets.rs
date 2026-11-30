//! The `chat.snippets` setting: a list of `{label, text}` entries, each a button above an agent's
//! composer that inserts its text at the cursor. Stored and checked as `chat.links.patterns` is
//! ([`crate::link_patterns`]): the value is the list as JSON, the file holds an array of tables, and
//! each entry is checked here so a client only ever sees entries it can draw.

use serde_json::{Map, Value};

const FIELDS: [&str; 2] = ["label", "text"];
/// The longest label, so a row of buttons stays one line.
const LABEL_MAX: usize = 40;

/// The list as the setting's value, or why it is refused.
pub(crate) fn take(value: &str) -> Result<String, String> {
    crate::link_patterns::take_list(value, "[{\"label\": \"…\", \"text\": \"…\"}, …]", entry)
}

/// The good entries of a file's array as the setting's value, and one line for each that is not.
pub(crate) fn from_file(items: &[toml::Value]) -> (String, Vec<String>) {
    crate::link_patterns::from_file_list(items, entry)
}

/// One entry as it will be stored.
fn entry(item: &Value) -> Result<Value, String> {
    let Value::Object(fields) = item else {
        return Err("is not a table".into());
    };
    if let Some(name) = fields.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(format!("has no field {name}; its fields are label and text"));
    }
    let text = |name: &str| -> Result<&str, String> {
        match fields.get(name) {
            None => Err(format!("has no {name}")),
            Some(Value::String(s)) => Ok(s.as_str()),
            Some(_) => Err(format!("{name} is not a string")),
        }
    };
    let label = text("label")?.trim();
    let body = text("text")?;
    if label.is_empty() || label.chars().count() > LABEL_MAX || label.chars().any(char::is_control) {
        return Err(format!(
            "label {label:?} is not 1 to {LABEL_MAX} characters on one line"
        ));
    }
    if body.is_empty() {
        return Err(format!("{label:?} has an empty text, so it would insert nothing"));
    }
    let mut out = Map::new();
    out.insert("label".into(), label.into());
    out.insert("text".into(), body.into());
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_good_list_is_kept_and_a_bad_entry_is_named() {
        let v = take(r#"[{"label":" Review ","text":"Review the diff.\n"},{"label":"Go","text":"go"}]"#).unwrap();
        let v: Value = serde_json::from_str(&v).unwrap();
        assert_eq!(v[0]["label"], "Review");
        assert_eq!(v[0]["text"], "Review the diff.\n");
        for bad in [
            r#"[{"label":"","text":"x"}]"#,
            r#"[{"label":"a","text":""}]"#,
            r#"[{"label":"a"}]"#,
            r#"[{"label":"a","text":"x","url":"y"}]"#,
            r#"[{"label":"a\nb","text":"x"}]"#,
            r#"{"label":"a","text":"x"}"#,
        ] {
            assert!(take(bad).is_err(), "{bad}");
        }
        let err = take(r#"[{"label":"a","text":"x"},{"label":"b"}]"#).unwrap_err();
        assert!(err.starts_with("entry 2: has no text"), "{err}");
    }

    #[test]
    fn a_file_keeps_the_good_entries_and_reads_back_the_same() {
        let table: toml::Table = toml::from_str(
            "s = [{ label = \"Hi\", text = \"hello\" }, { label = \"\", text = \"x\" }]",
        )
        .unwrap();
        let (kept, problems) = from_file(table["s"].as_array().unwrap());
        assert_eq!(problems.len(), 1);
        let mut doc = toml_edit::DocumentMut::new();
        doc["s"] = toml_edit::value(crate::link_patterns::to_toml(&kept));
        let parsed: toml::Table = toml::from_str(&doc.to_string()).unwrap();
        assert_eq!(from_file(parsed["s"].as_array().unwrap()), (kept, vec![]));
    }
}
