//! The logins an agent's model menu offers, and what picking one asks wheeld for.

/// The weekly share at which a login's figure is drawn as a warning, as the usage strip colours it.
const WARN_PCT: f64 = 80.;

/// One login of a harness, as the usage board reads it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LoginFact {
    pub name: String,
    /// Every config folder whose login is this account.
    pub dirs: Vec<String>,
    pub weekly_pct: Option<f64>,
}

/// One row of the Account section.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AccountChoice {
    pub name: String,
    /// What `pane_reload` sets the harness's home variable to; empty is the harness's own default.
    pub value: String,
    pub current: bool,
    /// "82% of week"; empty while the reading has no weekly window.
    pub weekly: String,
    pub warn: bool,
}

/// The variable a reload sets to change the login, and the default folder's name; none for a
/// harness with no account choice.
fn home_of(harness: &str) -> Option<(&'static str, &'static str)> {
    match harness {
        "claude" => Some(("CLAUDE_CONFIG_DIR", ".claude")),
        "codex" => Some(("CODEX_HOME", ".codex")),
        _ => None,
    }
}

#[uniffi::export]
pub fn account_variable(harness: String) -> Option<String> {
    home_of(&harness).map(|(var, _)| var.to_owned())
}

/// The rows for an agent running `harness` under the login wheeld names `profile`; empty unless
/// the harness takes a login and two or more can be picked.
#[uniffi::export]
pub fn account_choices(harness: String, logins: Vec<LoginFact>, profile: Option<String>, user_home: Option<String>) -> Vec<AccountChoice> {
    let Some((_, folder)) = home_of(&harness) else { return vec![] };
    // The default folder is picked by setting nothing: naming `~/.claude` in the variable is a
    // different Keychain login.
    let default = user_home.map(|home| format!("{home}/{folder}"));
    let rows: Vec<AccountChoice> = logins
        .into_iter()
        .filter_map(|login| {
            let value = if default.as_ref().is_some_and(|d| login.dirs.contains(d)) { String::new() } else { login.dirs.first()?.clone() };
            Some(AccountChoice {
                current: profile.as_deref() == Some(login.name.as_str()),
                weekly: login.weekly_pct.map(|p| format!("{}% of week", p.round())).unwrap_or_default(),
                warn: login.weekly_pct.is_some_and(|p| p >= WARN_PCT),
                value,
                name: login.name,
            })
        })
        .collect();
    if rows.len() < 2 { vec![] } else { rows }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(name: &str, dir: &str, pct: f64) -> LoginFact {
        LoginFact { name: name.into(), dirs: vec![dir.into()], weekly_pct: Some(pct) }
    }

    #[test]
    fn rows_name_the_current_login_and_send_nothing_for_the_default_folder() {
        let logins = vec![login(".claude", "/h/.claude", 82.), login(".claude-work", "/h/.claude-work", 26.4)];
        let rows = account_choices("claude".into(), logins.clone(), Some(".claude".into()), Some("/h".into()));
        assert_eq!(rows.iter().map(|r| (r.value.as_str(), r.current, r.weekly.as_str(), r.warn)).collect::<Vec<_>>(), [("", true, "82% of week", true), ("/h/.claude-work", false, "26% of week", false)]);
        assert!(account_choices("pi".into(), logins.clone(), None, None).is_empty());
        assert!(account_choices("claude".into(), logins[..1].to_vec(), None, None).is_empty());
    }
}
