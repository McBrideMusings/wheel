//! A pane reference: the one-line tag that names a pane on a server, and the block wheeld builds
//! from it for another agent to read. The tag's first word is [`TAG`]; a client finds a pasted or
//! sent reference by it.

/// The first word of a reference's tag line.
pub const TAG: &str = "wheel-pane:";

/// Which pane a reference names, and where it lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneRef {
    /// The server's name for people; only a label, the id is the key.
    pub server_name: String,
    /// The server's `host.id`, which `wheel --server` takes.
    pub server_id: String,
    pub pane: String,
    /// The agent's name, for an agent pane.
    pub agent: Option<String>,
    /// The pane's name, or its title when it has none.
    pub name: String,
}

impl PaneRef {
    /// `wheel-pane: dev 5f4898be-… p19500 w19502 "Pane reference design"`: the server's name with
    /// spaces made `-`, its id, the pane, the agent or `-`, and the pane's name in quotes.
    pub fn tag(&self) -> String {
        let server = if self.server_name.trim().is_empty() {
            "-".to_string()
        } else {
            self.server_name.split_whitespace().collect::<Vec<_>>().join("-")
        };
        let mut name = String::new();
        for c in self.name.chars() {
            if matches!(c, '"' | '\\') {
                name.push('\\');
            }
            name.push(if c == '\n' { ' ' } else { c });
        }
        format!(
            "{TAG} {server} {} {} {} \"{name}\"",
            self.server_id,
            self.pane,
            self.agent.as_deref().unwrap_or("-"),
        )
    }

    /// The reference a tag line names, or none when `line` is not one.
    pub fn parse_tag(line: &str) -> Option<PaneRef> {
        let mut rest = line.trim().strip_prefix(TAG)?.trim_start();
        let mut word = || {
            let end = rest.find(char::is_whitespace)?;
            let (w, tail) = rest.split_at(end);
            rest = tail.trim_start();
            Some(w.to_string())
        };
        let (server_name, server_id, pane, agent) = (word()?, word()?, word()?, word()?);
        let quoted = rest.strip_prefix('"')?.strip_suffix('"')?;
        let mut name = String::new();
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                name.push(chars.next()?);
            } else if c == '"' {
                return None;
            } else {
                name.push(c);
            }
        }
        Some(PaneRef {
            server_name: if server_name == "-" { String::new() } else { server_name },
            server_id,
            pane,
            agent: (agent != "-").then_some(agent),
            name,
        })
    }

    /// The block another agent reads: the tag, then the `wheel` commands that reach the pane. A
    /// `kind` of `agent` reads, asks and waits; a terminal reads and types; a browser reads its
    /// page; every kind can be shot.
    pub fn block(&self, kind: &str) -> String {
        let server = &self.server_id;
        let pane = &self.pane;
        let mut lines = vec![self.tag()];
        match (kind, self.agent.as_deref()) {
            ("agent", Some(agent)) => {
                lines.push(format!("read:  wheel --server {server} agent read {agent}"));
                lines.push(format!("ask:   wheel --server {server} agent send {agent} \"<message>\""));
                lines.push(format!("state: wheel --server {server} agent wait {agent}"));
            }
            ("terminal", _) => {
                lines.push(format!("read:  wheel --server {server} term read {pane}"));
                lines.push(format!("type:  wheel --server {server} term send {pane} \"<text>\" --enter"));
            }
            ("browser", _) => lines.push(format!("page:  wheel --server {server} pane where {pane}")),
            _ => {}
        }
        lines.push(format!("shot:  wheel --server {server} pane shot {pane} <file.png>"));
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(name: &str, agent: Option<&str>) -> PaneRef {
        PaneRef {
            server_name: "dev".into(),
            server_id: "5f4898be-4b9d-4503-9101-280dad3df66d".into(),
            pane: "p19500".into(),
            agent: agent.map(Into::into),
            name: name.into(),
        }
    }

    #[test]
    fn a_tag_parses_back_to_the_reference_it_came_from() {
        for r in [
            pane("Pane reference design", Some("w19502")),
            pane(r#"say "hi" \ there"#, None),
            pane("", Some("w1")),
            PaneRef { server_name: String::new(), ..pane("x", None) },
        ] {
            assert_eq!(PaneRef::parse_tag(&r.tag()), Some(r));
        }
    }

    #[test]
    fn a_server_name_with_spaces_is_one_word_in_the_tag() {
        let r = PaneRef { server_name: "Pierce's MacBook Pro".into(), ..pane("x", None) };
        assert_eq!(PaneRef::parse_tag(&r.tag()).unwrap().server_name, "Pierce's-MacBook-Pro");
    }

    #[test]
    fn a_line_that_is_not_a_tag_is_none() {
        for line in ["", "wheel-pane:", "wheel-pane: dev id p1 -", "wheel-pane: dev id p1 - unquoted", "read: wheel agent read w1"] {
            assert_eq!(PaneRef::parse_tag(line), None, "{line}");
        }
    }

    #[test]
    fn an_agent_block_reads_asks_and_waits_by_the_servers_id() {
        let block = pane("n", Some("w19502")).block("agent");
        let lines: Vec<&str> = block.lines().collect();
        assert_eq!(lines.len(), 5);
        assert!(lines[0].starts_with(TAG));
        assert!(lines[1].ends_with("agent read w19502"));
        assert!(lines.iter().skip(1).all(|l| l.contains("--server 5f4898be-4b9d-4503-9101-280dad3df66d")));
    }

    #[test]
    fn a_terminal_block_has_no_agent_lines() {
        let block = pane("n", None).block("terminal");
        assert!(block.contains("term read p19500") && !block.contains("agent"));
    }
}
