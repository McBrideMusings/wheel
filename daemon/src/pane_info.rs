//! What a pane is, as labelled values a person copies: one builder behind the clients' ⓘ popover
//! and `wheel pane info`, so every surface shows the same fields.

use tokio::sync::broadcast::error::RecvError;
use wheel_proto::{AgentLogin, InfoField, PaneKind, PaneLogin, ServerMsg, UsageAccount};

use crate::resume::{self, Harness};
use crate::server::AppState;
use crate::spaces::space_panes;

fn field(label: &str, value: impl Into<String>, hint: &str) -> InfoField {
    InfoField {
        label: label.into(),
        value: value.into(),
        hint: Some(hint.into()),
    }
}

/// A browser's field: its title and page, or why it did not say.
fn where_field(label: &str, hint: &str, found: Result<crate::render::Where, String>) -> InfoField {
    let value = match found {
        Ok(w) if w.title.is_empty() => w.url,
        Ok(w) => format!("{} ({})", w.url, w.title),
        Err(why) => why,
    };
    field(label, value, hint)
}

impl AppState {
    /// The config directory an agent pane running `harness` takes its login from (`running`, the
    /// one its agent was started with, else the `agent.<harness>.home` setting, else the harness's
    /// default), with no trailing `/`, and the usage account whose login lives there. None for a
    /// harness with no home at all.
    pub(crate) fn login_of(&self, harness: &str, running: Option<&std::path::Path>) -> Option<(String, Option<UsageAccount>)> {
        let parsed = Harness::parse(harness);
        let home = running
            .map(|h| h.display().to_string())
            .or_else(|| self.agent_home(harness).map(|h| h.display().to_string()))
            .or_else(|| {
                parsed
                    .and_then(|a| a.daemon_home())
                    .map(|h| h.display().to_string())
            })?;
        // The settings take only an absolute path; one ending in `/` still names the folder the
        // readings list without it.
        let home = match home.trim_end_matches('/') {
            "" => "/".to_string(),
            trimmed => trimmed.to_string(),
        };
        let account = match parsed {
            Some(Harness::Claude | Harness::Codex) => self.usage_account_in(std::path::Path::new(&home)),
            _ => None,
        };
        Some((home, account))
    }

    /// The login an agent pane running `harness` takes, as `status` lists it: the home
    /// [`Self::login_of`] finds and the billing and email of its account's reading.
    pub(crate) fn agent_login(&self, harness: &str, running: Option<&std::path::Path>) -> Option<AgentLogin> {
        let (home, account) = self.login_of(harness, running)?;
        let reading = account.and_then(|a| a.usage.reading);
        Some(AgentLogin {
            home,
            billing: reading.as_ref().and_then(|r| r.billing.clone()),
            email: reading.and_then(|r| r.email),
        })
    }

    /// Keep every agent's footer saying which login it runs under: again when the board, a
    /// setting or an agent's model changes.
    pub fn start_footer_logins(&self) {
        let mut rx = self.global.subscribe();
        let me = self.me.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(ServerMsg::UsageChanged { .. } | ServerMsg::Settings { req: None, .. } | ServerMsg::AgentConfig { .. } | ServerMsg::AgentStateChanged { .. }) | Err(RecvError::Lagged(_)) => {}
                    Ok(_) => continue,
                    Err(RecvError::Closed) => return,
                }
                let Some(state) = me.upgrade() else { return };
                state.refresh_footer_logins();
            }
        });
    }

    pub(crate) fn refresh_footer_logins(&self) {
        let agents: Vec<_> = self.agents.lock().unwrap().values().cloned().collect();
        if agents.is_empty() {
            return;
        }
        let board = self.usage_board();
        let user_home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
        for agent in agents {
            let harness = agent.harness().name();
            let logins = board.agents.iter().find(|a| a.id == harness).map_or(0, |a| a.accounts.len());
            let account = self.login_of(harness, agent.home()).and_then(|(_, account)| account);
            let provider = (harness == "pi").then(|| agent.model_provider()).flatten();
            let (profile, billing) = footer_login(harness, logins, account, provider);
            agent.set_footer_login(user_home.clone(), profile, billing);
        }
    }

    /// The pane `name` means — a pane id, or an agent pane's agent name — its kind and its fields.
    pub async fn pane_info(
        &self,
        name: &str,
    ) -> Result<(String, String, Vec<InfoField>, Option<PaneLogin>, String), String> {
        let (pane, kind, pane_cwd, site, pane_name) = {
            let spaces = self.spaces.lock().unwrap();
            let found = spaces.spaces.iter().find_map(|space| {
                space_panes(space)
                    .into_iter()
                    .find(|(id, kind)| {
                        *id == name
                            || matches!(kind, PaneKind::Agent { agent, .. } if agent == name)
                    })
                    .map(|(id, kind)| {
                        (
                            id.to_string(),
                            kind.clone(),
                            space
                                .pane_cwd(id)
                                .map_or_else(crate::spaces::home_dir, str::to_string),
                            space.site_of(id),
                            space.trees().find_map(|t| crate::authorship::leaf(t, id)).and_then(|n| match n {
                                wheel_proto::Node::Pane { name, title, .. } => name.clone().or_else(|| title.clone()),
                                _ => None,
                            }),
                        )
                    })
            });
            found.ok_or_else(|| format!("no pane {name}"))?
        };
        let pane_field = field(
            "Pane",
            pane.clone(),
            "wheel pane … and wheel agent … take it",
        );
        let agent_name = match &kind {
            PaneKind::Agent { agent, .. } => Some(agent.clone()),
            _ => None,
        };
        let mut login = None;
        let (kind_name, fields) = match kind {
            PaneKind::Agent {
                agent,
                harness,
                conversation,
                place,
                ..
            } => {
                let live = self.agent(&agent).ok();
                let conversation = live
                    .as_ref()
                    .and_then(|s| s.saved_conversation().or_else(|| s.conversation_id()))
                    .or(conversation);
                let parsed = Harness::parse(&harness);
                let place = place.map(|p| *p).unwrap_or_default();
                // An agent not running yet shows the home it picked, which is the one it starts with.
                let picked = parsed.and_then(|h| place.env.get(h.home_var())).filter(|h| !h.is_empty());
                let found = match &live {
                    Some(l) => self.login_of(&harness, l.home()),
                    None => self.login_of(&harness, picked.map(std::path::Path::new)),
                };
                let home = found.as_ref().map(|(dir, _)| dir.clone());
                if let Some((dir, account)) = found {
                    login = Some(PaneLogin { dir, account });
                }
                let weekly = login
                    .as_ref()
                    .and_then(|l| l.account.as_ref())
                    .map(|a| match &a.usage.reading {
                        // Only the weekly window; an API-billed login or one with other windows has none.
                        Some(r) => match r.windows.iter().find(|w| w.id == "weekly") {
                            Some(w) => match &w.resets_at {
                                Some(at) => format!("{}% (resets {at})", w.pct.round()),
                                None => format!("{}%", w.pct.round()),
                            },
                            None => match &r.billing {
                                Some(b) => format!("no weekly window ({b})"),
                                None => "no weekly window".into(),
                            },
                        },
                        None => a.usage.why.clone().unwrap_or_else(|| "no reading".into()),
                    })
                    .unwrap_or_else(|| "no usage reading".into());
                let home = home.unwrap_or_else(|| "-".into());
                let mut fields = vec![field(
                    "Program",
                    parsed.map_or(harness.clone(), |a| a.title().to_string()),
                    "which program this pane runs",
                )];
                fields.push(field(
                    "Conversation",
                    conversation.unwrap_or_else(|| "-".into()),
                    &format!(
                        "the agent's own id; {} --resume takes it",
                        parsed.map_or(harness.clone(), |a| a.name().to_string())
                    ),
                ));
                fields.push(pane_field);
                fields.push(field(
                    "Agent",
                    agent,
                    "Wheel's name for this agent",
                ));
                fields.push(field(
                    "Home",
                    home,
                    &format!("{}, the config directory the agent runs with", parsed.map_or("its home variable", |a| a.home_var())),
                ));
                fields.push(field(
                    "Weekly",
                    weekly,
                    "the weekly limit of the account whose login lives in Home",
                ));
                fields.push(field("Directory", pane_cwd, "where the agent runs"));
                ("agent", fields)
            }
            PaneKind::Terminal { term, agent, .. } => {
                let live = self.term(&term);
                let foreground = live.as_ref().and_then(|t| t.foreground());
                let directory = foreground.and_then(resume::process_cwd).unwrap_or(pane_cwd);
                let mut fields = vec![
                    pane_field,
                    field("Directory", directory, "where the shell is now"),
                    field(
                        "Program",
                        foreground
                            .and_then(resume::process_name)
                            .unwrap_or_else(|| "-".into()),
                        "what holds the terminal's foreground",
                    ),
                ];
                if let Some(agent) = agent {
                    fields.push(field(
                        "Conversation",
                        agent.conversation,
                        &format!("the agent's own id; {} --resume takes it", agent.name),
                    ));
                }
                ("terminal", fields)
            }
            PaneKind::Web { artifact, .. } => {
                let folder = self
                    .artifact_entry(&artifact, &pane_cwd)
                    .ok()
                    .flatten()
                    .and_then(|e| e.watch_dir())
                    .map_or_else(|| "-".into(), |d| d.display().to_string());
                let mut fields = vec![
                    pane_field,
                    field(
                        "Artifact",
                        format!("{} {}", artifact.scope().name(), artifact.name()),
                        "scope and name",
                    ),
                    field("Folder", folder, "where the page is"),
                ];
                let refresh = self.refreshes().await.into_iter().find(|r| r.pane == pane);
                if let Some(refresh) = refresh {
                    fields.push(field(
                        "Refresh",
                        refresh.command,
                        "the command that feeds the page",
                    ));
                    let last = match &refresh.last {
                        None => "not run yet".to_string(),
                        Some(run) => match (run.exit, &run.error) {
                            (Some(code), _) => format!("exit {code}"),
                            (None, Some(why)) => why.clone(),
                            (None, None) => "no exit status".into(),
                        },
                    };
                    fields.push(field("Last exit", last, "how the last run ended"));
                }
                ("web", fields)
            }
            PaneKind::Browser { url, .. } => {
                let mut fields = vec![pane_field, field("Home", url, "the page the Mac's and the phone's browsers open at; each then browses on its own")];
                // Each attached browser is asked at once, so the wait is the slowest, not the sum.
                let phones = self.attached_phones();
                let mac = async {
                    if self.mac_attached() {
                        self.pane_where_of(&pane, None).await
                    } else {
                        Err("not attached".to_string())
                    }
                };
                let phone_asks = futures_util::future::join_all(
                    phones.iter().map(|name| self.pane_where_of(&pane, Some(name))),
                );
                let (mac, phone_answers) = tokio::join!(mac, phone_asks);
                fields.push(where_field("Mac", "the page the Mac's browser is on now", mac));
                for (name, answer) in phones.iter().zip(phone_answers) {
                    fields.push(where_field(
                        &format!("Phone {name}"),
                        "the page this phone's browser is on now",
                        answer,
                    ));
                }
                ("browser", fields)
            }
            PaneKind::Files { root, file, .. } => {
                let mut fields = vec![pane_field, field("Folder", root, "the folder this pane may read and write")];
                if let Some(file) = file {
                    fields.push(field("File", file, "the one file the pane shows"));
                }
                ("files", fields)
            }
            PaneKind::Plugin { plugin, pane: entry, .. } => (
                "plugin",
                vec![
                    pane_field,
                    field("Plugin", plugin, "wheel plugin describe takes it"),
                    field("Plugin pane", entry, "the plugin's pane this one shows"),
                    field("Folder", pane_cwd, "the directory the pane's feeds are read in"),
                    field("Data", format!("wheel pane data {pane}"), "prints what the pane shows, as JSON"),
                ],
            ),
            _ => ("empty", vec![pane_field]),
        };
        let mut fields = fields;
        if let Some(site) = site {
            fields.insert(
                1.min(fields.len()),
                field("Place", site.name(), "grid, popped or backgrounded"),
            );
        }
        tracing::info!(pane = %pane, kind = kind_name, fields = fields.len(), "pane info");
        let reference = wheel_proto::pane_ref::PaneRef {
            server_name: self.server_name(),
            server_id: self.server_id().to_string(),
            pane: pane.clone(),
            agent: agent_name,
            name: pane_name.unwrap_or_default(),
        }
        .block(kind_name);
        Ok((pane, kind_name.into(), fields, login, reference))
    }
}

/// The login and payer a footer says: the account's name only while the harness has two or more
/// logins, and pi's model provider in place of a reading's billing.
fn footer_login(harness: &str, logins: usize, account: Option<wheel_proto::UsageAccount>, provider: Option<String>) -> (Option<String>, Option<String>) {
    let profile = account.as_ref().filter(|_| logins >= 2).map(|a| a.name.clone());
    let billing = if harness == "pi" { provider } else { account.and_then(|a| a.usage.reading?.billing) };
    (profile, billing.filter(|b| !b.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two silent Mac apps and a silent phone: each side of `pane info` has one deadline however
    /// many clients it has, and the sides wait together. Time is tokio's paused clock.
    #[tokio::test(start_paused = true)]
    async fn silent_browsers_cost_one_wait_in_all() {
        let base = crate::test_support::scratch();
        let state = crate::server::AppState::new("/dev/null".into(), "t".into(), base.join("inst"), "/bin/false".into());
        let space = state.space_create(Some(base.display().to_string()), None, None, None).unwrap();
        let wheel_proto::Node::Pane { id: pane, .. } = space.root else { panic!("a new space is one pane") };
        state.pane_set_kind(&pane, wheel_proto::NewPaneKind::Browser, None, None, Some("https://home.example/".into()), None).await.unwrap();
        let mut queues = Vec::new();
        for (port, side, name) in [(1, crate::render::Side::Mac, "a"), (2, crate::render::Side::Mac, "b"), (3, crate::render::Side::Phone, "p")] {
            let (out, queue) = tokio::sync::mpsc::channel(4);
            state.renderers.offer(std::net::SocketAddr::from(([127, 0, 0, 1], port)), out, None, side, name.into());
            queues.push(queue);
        }
        let started = tokio::time::Instant::now();
        let (_, _, fields, _, _) = state.pane_info(&pane).await.unwrap();
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(3));
        let silent: Vec<_> = fields.iter().filter(|f| f.value == "no answer within 3s").map(|f| f.label.as_str()).collect();
        assert_eq!(silent, ["Mac", "Phone p"]);
    }
    use wheel_proto::{UsageAccount, UsageInfo, UsageKind, UsageReading};

    fn account(billing: Option<&str>) -> Option<UsageAccount> {
        let reading = UsageReading { windows: vec![], billing: billing.map(str::to_owned), extra_usage: None, email: None, read_at: 0 };
        let usage = UsageInfo { kind: UsageKind::Fresh, reading: Some(reading), age_secs: None, why: None, source: String::new() };
        Some(UsageAccount { id: "a".into(), name: ".claude".into(), dirs: vec![], usage })
    }

    #[test]
    fn the_footer_names_the_login_only_among_several_and_pi_its_provider() {
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(footer_login("claude", 1, account(Some("Max 20x")), None), (None, some("Max 20x")));
        assert_eq!(footer_login("claude", 2, account(Some("")), None), (some(".claude"), None));
        assert_eq!(footer_login("claude", 2, None, None), (None, None));
        assert_eq!(footer_login("pi", 0, None, some("anthropic")), (None, some("anthropic")));
    }
}
