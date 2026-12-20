//! `link_preview`: what a link names, asked of the plugins whose `[[link]]` patterns match it.
//! Only machine and built-in packages are asked: a preview starts a backend with no act by the
//! person, so a project folder must not be able to supply one.

use crate::backends::Source;
use crate::server::AppState;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use wheel_proto::{LinkCard, PluginScope};

/// Cards by (package, directory, address); `None` is a provider that declined.
pub(crate) type LinkCache = moka::future::Cache<(String, String, String), Option<Arc<LinkCard>>>;

const TTL: Duration = Duration::from_secs(300);
const CARDS: u64 = 1000;
const IMAGE_ADDRESS: usize = 2048;

pub(crate) fn cache() -> LinkCache {
    moka::future::Cache::builder().max_capacity(CARDS).time_to_live(TTL).build()
}

/// Whether `pattern` covers `address`. In a URL the `*` of the host part never reaches past the
/// host, so `https://*.github.com/*` does not match another site's path; a pattern with no
/// `://` matches no URL.
fn link_matches(pattern: &str, address: &str) -> bool {
    use crate::plugins::glob_match;
    fn split(s: &str) -> Option<(&str, &str, &str)> {
        let (scheme, rest) = s.split_once("://")?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        Some((scheme, &rest[..end], &rest[end..]))
    }
    match (split(pattern), split(address)) {
        (Some(p), Some(a)) => glob_match(p.0, a.0) && glob_match(p.1, a.1) && glob_match(p.2, a.2),
        (None, None) => glob_match(pattern, address),
        _ => false,
    }
}

/// A backend's answer as a card: `null` declines; text is cut to what a card can show, and a
/// picture that is bytes rather than an address is refused.
fn card_from(value: serde_json::Value) -> Result<Option<LinkCard>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let mut card: LinkCard = serde_json::from_value(value).map_err(|e| format!("not a link card: {e}"))?;
    let cut = |s: &mut String, max: usize| {
        if let Some((at, _)) = s.char_indices().nth(max) {
            s.truncate(at);
        }
    };
    if card.title.trim().is_empty() {
        return Err("not a link card: it has no title".into());
    }
    if card.image.as_deref().is_some_and(|i| i.starts_with("data:") || i.len() > IMAGE_ADDRESS) {
        return Err("not a link card: its image is not a URL or a path".into());
    }
    cut(&mut card.title, 300);
    card.lines.truncate(8);
    card.badges.truncate(6);
    let badges = card.badges.iter_mut().map(|b| &mut b.text);
    for s in card.subtitle.iter_mut().chain(card.icon.iter_mut()).chain(card.lines.iter_mut()).chain(badges) {
        cut(s, 300);
    }
    if let Some(body) = &mut card.body {
        cut(body, 4000);
    }
    Ok(Some(card))
}

impl AppState {
    /// The card for `address` and the plugin that gave it: the machine packages then the built-ins
    /// that match are asked in turn until one does not decline. `None` when none answers; an error
    /// when none answers and one failed.
    pub(crate) async fn link_preview(
        &self,
        address: &str,
        space: Option<String>,
        pane: Option<String>,
        dir: Option<String>,
    ) -> Result<Option<(String, LinkCard)>, String> {
        let state = self.me.upgrade().ok_or("wheeld is stopping")?;
        let wanted = address.to_string();
        let (from, space_dir, providers) = tokio::task::spawn_blocking(move || {
            // The directory a relative address is read from: the one given, the pane's, the space's.
            let from = match (&dir, &pane) {
                (Some(dir), _) => crate::dirs::expand_home(dir),
                (None, Some(pane)) => {
                    // A mirror reads from its source's directory.
                    let shown = wheel_proto::shown_pane(&state.spaces.lock().unwrap().spaces, pane)
                        .map(|(shown, _)| shown.to_string())
                        .ok_or_else(|| format!("no pane {pane}"))?;
                    state.pane_dir(&shown)?
                }
                (None, None) => state.settings_space(space.as_deref())?.map(|(_, cwd)| cwd).unwrap_or_default(),
            };
            // The space a started backend runs for: the one named, else none.
            let space_dir = state.settings_space(space.as_deref())?.map(|(_, cwd)| cwd).unwrap_or_default();
            let lookup = state.plugin_lookup_dir(space.as_deref(), pane.as_deref(), dir.as_deref())?;
            let packages = crate::plugins::discover(lookup.as_deref(), &state.machine_plugins());
            let providers: Vec<(String, String, String)> = packages
                .iter()
                .filter(|p| p.info.scope != PluginScope::Project && p.info.error.is_none())
                // A package another one of its id shadows is not asked.
                .filter(|p| crate::plugins::resolve(&packages, &p.info.id).is_ok_and(|r| r.key() == p.key()))
                .filter_map(|p| {
                    let link = p.info.links.iter().find(|l| l.patterns.iter().any(|m| link_matches(m, &wanted)))?;
                    Some((p.info.id.clone(), p.key(), link.action.clone()))
                })
                .collect();
            Ok::<_, String>((from, space_dir, providers))
        })
        .await
        .map_err(|e| format!("plugin lookup failed: {e}"))??;

        let mut failed = None;
        for (plugin, key, action) in providers {
            let ask = async {
                // No space directory: a project's wheel.toml cannot redirect the backend.
                let source: Source = self.backend_source(None, &plugin).await?;
                let value = self.call_backend(&source, &plugin, &action, &space_dir, &from, json!({ "address": address })).await?;
                Ok::<_, String>(card_from(value)?.map(Arc::new))
            };
            let cached = self.link_cache.try_get_with((key, from.clone(), address.to_string()), ask).await;
            match cached {
                Ok(Some(card)) => {
                    tracing::info!(%plugin, address_bytes = address.len(), "link preview given");
                    return Ok(Some((plugin, (*card).clone())));
                }
                Ok(None) => tracing::debug!(%plugin, %address, "link provider declined"),
                Err(why) => {
                    // The address stays at debug: a URL can carry a token.
                    tracing::warn!(%plugin, %why, "link provider failed");
                    tracing::debug!(%plugin, %address, "link provider failed");
                    failed = Some(format!("{plugin}: {why}"));
                }
            }
        }
        failed.map_or(Ok(None), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_wildcard_stays_in_the_host() {
        assert!(link_matches("https://github.com/*/*/pull/*", "https://github.com/a/b/pull/1"));
        assert!(link_matches("https://*.github.com/*", "https://gist.github.com/x"));
        assert!(!link_matches("https://*.github.com/*", "https://evil.example/x.github.com/y"));
        assert!(!link_matches("*.rs", "https://example.com/main.rs"));
        assert!(link_matches("*.rs", "src/main.rs"));
    }

    #[test]
    fn a_card_needs_a_title_and_null_declines() {
        assert_eq!(card_from(serde_json::Value::Null), Ok(None));
        assert!(card_from(json!({"title": " "})).is_err());
        assert!(card_from(json!({"title": "t", "extra": 1})).is_err());
        let card = card_from(json!({"title": "é".repeat(400), "tone": "done"})).unwrap().unwrap();
        assert_eq!(card.title.chars().count(), 300);
        assert!(card_from(json!({"title": "t", "image": "data:image/png;base64,AAAA"})).is_err());
        let long = card_from(json!({"title": "t", "icon": "i".repeat(400), "badges": [{"text": "b".repeat(400)}]}));
        let long = long.unwrap().unwrap();
        assert_eq!((long.icon.unwrap().len(), long.badges[0].text.len()), (300, 300));
    }
}
