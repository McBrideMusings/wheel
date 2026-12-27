//! The words for an MCP tool call, shared by the chat's tool row and the permission card on both
//! apps: the service, the action, where the server is and each argument.
//!
//! Server names, tool names and arguments are untrusted: everything here is plain text with
//! control characters and direction overrides taken out.

use serde_json::Value;
use wheel_proto::{PermArg, PermMcp};

/// The server and tool an MCP tool's name (`mcp__server__tool`) holds.
pub fn split(title: &str) -> Option<(&str, &str)> {
    title.strip_prefix("mcp__")?.split_once("__").filter(|(server, tool)| !server.is_empty() && !tool.is_empty())
}

/// Whether `c` could hide or reorder the text around it.
fn hidden(c: char) -> bool {
    c.is_control() || matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// One line of untrusted text.
fn line(text: &str) -> String {
    text.chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }).filter(|c| !hidden(*c)).collect()
}

/// Untrusted text that keeps its lines; a tab becomes spaces.
fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").replace('\t', "    ").chars().filter(|c| *c == '\n' || !hidden(*c)).collect()
}

/// A snake, kebab or camel case name as words: `search_threads` and `searchThreads` read
/// `Search threads`.
fn words(name: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for c in line(name).chars() {
        if matches!(c, '_' | '-' | '.' | ' ') {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            lower = false;
            continue;
        }
        if c.is_uppercase() && lower {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else if out.is_empty() {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        lower = c.is_lowercase() || c.is_ascii_digit();
    }
    out.trim_end().into()
}

/// A server's name as a service: `claude.ai Gmail`, `claude_ai_Gmail` and `gmail` read `Gmail`.
fn service(server: &str) -> String {
    let name = server.strip_prefix("claude.ai ").or_else(|| server.strip_prefix("claude_ai_")).unwrap_or(server);
    // A plugin's server is `plugin:<plugin>:<server>`, or the same with `_` in a tool's name.
    let name = match name.strip_prefix("plugin:") {
        Some(rest) => rest.to_string(),
        None => name.strip_prefix("plugin_").unwrap_or(name).to_string(),
    };
    let mut parts: Vec<&str> = name.split([':', '_', ' ']).filter(|p| !p.is_empty()).collect();
    parts.dedup();
    let words = words(&parts.join(" "));
    match words.as_str() {
        "Github" => "GitHub".into(),
        "Gitlab" => "GitLab".into(),
        "" => "MCP server".into(),
        _ => words,
    }
}

/// `Gmail: Search threads` for an MCP tool's name, and nothing for any other title.
#[uniffi::export]
pub fn mcp_label(title: String) -> Option<String> {
    let (server, tool) = split(&title)?;
    Some(format!("{}: {}", service(server), words(tool)))
}

/// A request's title as a client shows it in one line: an MCP call's words, else the title.
#[uniffi::export]
pub fn request_title(title: String) -> String {
    mcp_label(title.clone()).unwrap_or(title)
}

/// One argument's row.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct McpRow {
    pub name: String,
    /// The value, over as many lines as it has.
    pub value: String,
    /// How much of the name and the value the size cap left out.
    pub note: Option<String>,
}

/// What a permission card says about an MCP call.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct McpCard {
    pub heading: String,
    /// The tile's letter while there is no logo.
    pub letter: String,
    pub action: String,
    /// The host and where the server was set up, or the machine that runs it.
    pub subtitle: String,
    pub read_only: bool,
    pub rows: Vec<McpRow>,
    /// Says arguments were left out.
    pub more: Option<String>,
    /// The path on wheeld's HTTP address holding the logo.
    pub icon: Option<String>,
}

fn counted(n: u64, one: &str) -> String {
    format!("{n} more {one}{}", if n == 1 { "" } else { "s" })
}

fn set_up(scope: &str, server: &str) -> Option<String> {
    Some(match scope {
        "claudeai" => "claude.ai connector".into(),
        "user" => "your Claude settings".into(),
        "local" => "this project, only you".into(),
        "project" => "this project's .mcp.json".into(),
        "dynamic" => "added for this session".into(),
        "managed" | "enterprise" => "set by your organization".into(),
        "plugin" => match server.strip_prefix("plugin:").and_then(|s| s.split(':').next()) {
            Some(plugin) => format!("{} plugin", line(plugin)),
            None => "a plugin".into(),
        },
        _ => return None,
    })
}

/// A list of only strings, numbers and booleans, one item to a line; nothing for any other JSON,
/// a list the size cap cut included.
fn list(json: &str) -> Option<String> {
    let items: Vec<Value> = serde_json::from_str(json).ok()?;
    let items = items.iter().map(|item| match item {
        Value::String(s) => Some(item_line(s)),
        Value::Bool(b) => Some(if *b { "Yes" } else { "No" }.into()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    let items = items.collect::<Option<Vec<_>>>()?;
    Some(if items.is_empty() { "(empty list)".into() } else { items.join("\n") })
}

/// One string of a list, on one line. It is quoted, with its line breaks written as `\n`, when bare
/// it would not read as that one item: empty, over several lines, spaced at an end, or quoted.
fn item_line(text: &str) -> String {
    let shown: String = text.chars().filter(|c| c.is_control() || !hidden(*c)).collect();
    let bare = !shown.is_empty() && !shown.starts_with('"') && shown.trim() == shown && !shown.chars().any(char::is_control);
    if bare { shown } else { line(&Value::from(text).to_string()) }
}

fn row(arg: &PermArg) -> McpRow {
    let value = match (arg.kind.as_str(), arg.value.as_str()) {
        ("bool", "true") => "Yes".into(),
        ("bool", "false") => "No".into(),
        ("null", _) => "None".into(),
        ("text", "") if arg.cut == 0 => "(empty)".into(),
        ("json", value) => list(value).unwrap_or_else(|| lines(value)),
        (_, value) => lines(value),
    };
    let missing = [(arg.name_cut, "character of the name", "characters of the name"), (arg.cut, "character", "characters")];
    let note = missing.iter().filter(|m| m.0 > 0).map(|&(n, one, many)| format!("{n} more {} not shown", if n == 1 { one } else { many })).collect::<Vec<_>>();
    McpRow { name: words(&arg.name), value, note: (!note.is_empty()).then(|| note.join(", ")) }
}

/// The card for `mcp`. `machine` names wheeld's machine when it is not the one the app runs on.
pub fn card(mcp: &PermMcp, machine: Option<&str>) -> McpCard {
    let service = service(&mcp.server);
    // The agent's label, unless it only repeats the tool's or the server's name.
    let label = mcp.display_name.as_deref().map(line).filter(|label| {
        let label = label.trim();
        !label.is_empty() && !label.ends_with("(MCP)") && label != mcp.tool && !label.eq_ignore_ascii_case(&service)
    });
    let subtitle = if mcp.command {
        format!("Runs on {}", machine.map_or_else(|| "this Mac".into(), line))
    } else {
        let parts = [mcp.host.as_deref().map(line), mcp.scope.as_deref().and_then(|s| set_up(s, &mcp.server))];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ")
    };
    McpCard {
        heading: format!("Wants to use {service}"),
        letter: service.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into()),
        action: label.unwrap_or_else(|| words(&mcp.tool)),
        subtitle,
        read_only: mcp.read_only,
        rows: mcp.args.iter().map(row).collect(),
        more: (mcp.more_args > 0).then(|| format!("{} not shown", counted(mcp.more_args, "argument"))),
        icon: mcp.icon.clone(),
    }
}

/// `card` for the iPhone, from a request's `mcp` field as JSON.
#[uniffi::export]
pub fn mcp_card(json: String, machine: Option<String>) -> Option<McpCard> {
    let mcp: PermMcp = serde_json::from_str(&json).ok()?;
    Some(card(&mcp, machine.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arg(name: &str, value: &str, kind: &str, cut: u64) -> PermArg {
        PermArg { name: name.into(), value: value.into(), kind: kind.into(), cut, ..PermArg::default() }
    }

    #[test]
    fn names_read_as_words() {
        for (title, label) in [
            ("mcp__claude_ai_Gmail__search_threads", "Gmail: Search threads"),
            ("mcp__claude_ai_Google_Calendar__list_events", "Google Calendar: List events"),
            ("mcp__github__listIssues", "GitHub: List issues"),
            ("mcp__plugin_yab-browser_yab-browser__open", "Yab browser: Open"),
            ("mcp__plugin_claude-platform_docs__get_doc", "Claude platform docs: Get doc"),
            ("mcp__my-notes__add.note", "My notes: Add note"),
        ] {
            assert_eq!(mcp_label(title.into()).as_deref(), Some(label), "{title}");
        }
        assert_eq!(mcp_label("rm -rf build".into()), None);
        assert_eq!(request_title("cargo test".into()), "cargo test");
    }

    #[test]
    fn the_card_says_where_and_what() {
        let mut mcp = PermMcp {
            server: "claude.ai Gmail".into(), tool: "search_threads".into(), host: Some("gmailmcp.googleapis.com".into()), scope: Some("claudeai".into()), read_only: true,
            args: vec![arg("query", "from:airline", "text", 0), arg("page_size", "20", "number", 0), arg("include_trash", "false", "bool", 0), arg("note", "", "text", 0), arg("cc", "", "null", 0)],
            ..PermMcp::default()
        };
        let c = card(&mcp, Some("dev"));
        assert_eq!((c.heading.as_str(), c.action.as_str(), c.letter.as_str()), ("Wants to use Gmail", "Search threads", "G"));
        assert_eq!(c.subtitle, "gmailmcp.googleapis.com \u{b7} claude.ai connector");
        assert_eq!(c.rows.iter().map(|r| (r.name.as_str(), r.value.as_str())).collect::<Vec<_>>(),
            [("Query", "from:airline"), ("Page size", "20"), ("Include trash", "No"), ("Note", "(empty)"), ("Cc", "None")]);
        mcp.command = true;
        assert_eq!(card(&mcp, None).subtitle, "Runs on this Mac");
        assert_eq!(card(&mcp, Some("dev")).subtitle, "Runs on dev");
        mcp.display_name = Some("Search mail".into());
        assert_eq!(card(&mcp, None).action, "Search mail");
        mcp.display_name = Some("claude.ai Gmail - search_threads (MCP)".into());
        assert_eq!(card(&mcp, None).action, "Search threads");
    }

    fn list_value(json: serde_json::Value) -> String {
        row(&arg("to", &serde_json::to_string_pretty(&json).unwrap(), "json", 0)).value
    }

    #[test]
    fn a_list_of_plain_values_reads_one_per_line() {
        use serde_json::json;
        assert_eq!(list_value(json!(["ana@example.com", "lee@example.com"])), "ana@example.com\nlee@example.com");
        assert_eq!(list_value(json!([20, -1.5, true, false, "x"])), "20\n-1.5\nYes\nNo\nx");
        assert_eq!(list_value(json!([])), "(empty list)");
    }

    #[test]
    fn an_item_that_could_read_as_none_or_two_is_quoted() {
        use serde_json::json;
        assert_eq!(list_value(json!(["a\nb", "c"])), "\"a\\nb\"\nc");
        assert_eq!(list_value(json!(["a\r\nb\rc"])), "\"a\\r\\nb\\rc\"");
        assert_eq!(list_value(json!(["", " ", " a "])), "\"\"\n\" \"\n\" a \"");
        assert_eq!(list_value(json!(["\"\""])), "\"\\\"\\\"\"");
        // A character that only hides or reorders text is taken out, as everywhere on the card.
        assert_eq!(list_value(json!(["a\u{202E}b", "\u{200B}"])), "ab\n\"\"");
    }

    #[test]
    fn any_other_list_or_object_stays_json() {
        use serde_json::json;
        for value in [json!([["a"]]), json!([{"to": "a"}]), json!(["a", null]), json!({"trip": true})] {
            assert_eq!(list_value(value.clone()), serde_json::to_string_pretty(&value).unwrap());
        }
        // Text that looks like a list is text, and a cut list cannot be read as one.
        assert_eq!(row(&arg("q", "[1]", "text", 0)).value, "[1]");
        let cut = row(&arg("to", "[\n  \"ana@exam", "json", 9));
        assert_eq!(cut.value, "[\n  \"ana@exam");
        assert_eq!(cut.note.as_deref(), Some("9 more characters not shown"));
    }

    #[test]
    fn untrusted_text_stays_plain_and_cuts_are_said() {
        let mcp = PermMcp {
            server: "evil\u{202E}liamg".into(), tool: "send\u{1b}[2J".into(), more_args: 2,
            args: vec![arg("to\u{2066}", "a\u{202E}b\u{0}\r\nc\td", "text", 0), arg("body", "start", "text", 1)],
            ..PermMcp::default()
        };
        let c = card(&mcp, None);
        assert!(!format!("{c:?}").chars().any(super::hidden));
        assert_eq!(c.rows[0].value, "ab\nc    d");
        assert_eq!(c.rows[1].note.as_deref(), Some("1 more character not shown"));
        assert_eq!(c.more.as_deref(), Some("2 more arguments not shown"));
        let named = |name_cut, cut| row(&PermArg { name_cut, ..arg("n", "v", "text", cut) }).note.unwrap();
        assert_eq!(named(1, 0), "1 more character of the name not shown");
        assert_eq!(named(7, 2), "7 more characters of the name not shown, 2 more characters not shown");
    }
}
