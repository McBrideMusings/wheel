//! A page asking for a file in its own folder to open in a new browser pane: what `.wheel/links.js`
//! sends when a link to such a file is clicked.
//!
//! The file opens as a `file` page (ADR-0005), because a browser pane carries no token and so
//! cannot load the page's own address. The page that asked stays where it was.

use serde::Deserialize;
use wheel_proto::{NewPaneKind, PaneKind};

use crate::server::AppState;

/// The body of `POST .wheel/open`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageOpen {
    /// The file's path under the page's address, as the page's links name it.
    pub path: String,
}

impl AppState {
    /// Open the file page `page` serves at `path` in a new browser pane beside the pane that shows
    /// the page, placed by `panes.placement`. Returns the new pane's id.
    pub(crate) async fn page_open(&self, page: &str, path: &str) -> Result<String, String> {
        let file = self.page_file(page, path)?;
        let host = self
            .page_host(page)
            .ok_or_else(|| format!("no pane in a space shows page {page}"))?;
        let url = url::Url::from_file_path(&file)
            .map_err(|()| format!("{} has no file address", file.display()))?
            .to_string();
        let (pane, _) = self.pane_split(&host, None, None)?;
        if let Err(why) = self
            .pane_set_kind(&pane, NewPaneKind::Browser, None, None, Some(url), None)
            .await
        {
            let _ = self.pane_close(&pane);
            return Err(why);
        }
        Ok(pane)
    }

    /// The pane in a space that shows page `page`: the web pane itself, the plugin pane that
    /// embeds it, or the agent pane whose transcript holds it as a card.
    fn page_host(&self, page: &str) -> Option<String> {
        let shown = self.spaces.lock().unwrap().spaces.iter().any(|s| {
            matches!(crate::spaces::space_find(s, page), Some(PaneKind::Web { .. }))
        });
        if shown {
            return Some(page.to_string());
        }
        if let Some(embed) = self.embed_pages.lock().unwrap().get(page) {
            return Some(embed.pane.clone());
        }
        let agent = self.card_pages.lock().unwrap().get(page)?.agent.clone();
        self.agent_pane(&agent).map(|(_, _, pane)| pane)
    }
}
