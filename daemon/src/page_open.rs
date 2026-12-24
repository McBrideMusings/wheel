//! A page asking for a file in its own folder to open in a new browser pane: what `.wheel/links.js`
//! sends when a link to such a file is clicked.
//!
//! The file opens as a `file` page (ADR-0005), because a browser pane carries no token and so
//! cannot load the page's own address. The page that asked stays where it was. A file page loads
//! with read access to the whole disk, so only a file whose type runs no script opens this way: an
//! HTML, SVG or XML file, or one of no known type, is refused, and links.js follows that link in
//! the page's own pane, where it stays confined to the folder.

use std::path::Path;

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

/// Why a page's file did not open.
#[derive(Debug)]
pub(crate) enum Refused {
    /// The file's type can run script, so it is shown only inside the page's own folder.
    Script(String),
    /// Anything else: no such file in the folder, no pane to open beside, the split failed.
    Other(String),
}

/// Whether `file` can run script when a browser loads it, judged by its extension the way the
/// browser types a file page: HTML, XHTML, SVG, any XML, and a type nobody knows.
fn runs_script(file: &Path) -> bool {
    let Some(mime) = mime_guess::from_path(file).first() else {
        return true;
    };
    let (kind, sub) = (mime.type_().as_str(), mime.subtype().as_str());
    let suffix = mime.suffix().map(|s| s.as_str());
    sub == "html" || sub == "xml" || suffix == Some("xml") || (kind == "image" && sub == "svg")
}

impl AppState {
    /// Open the file page `page` serves at `path` in a new browser pane beside the pane that shows
    /// the page, placed by `panes.placement`. Returns the new pane's id.
    pub(crate) async fn page_open(&self, page: &str, path: &str) -> Result<String, Refused> {
        let file = self.page_file(page, path).map_err(Refused::Other)?;
        if runs_script(&file) {
            return Err(Refused::Script(format!(
                "{path:?} can run script, so it opens only in the page's own pane"
            )));
        }
        let host = self
            .page_host(page)
            .ok_or_else(|| Refused::Other(format!("no pane in a space shows page {page}")))?;
        let url = url::Url::from_file_path(&file)
            .map_err(|()| Refused::Other(format!("{} has no file address", file.display())))?
            .to_string();
        let (pane, _) = self.pane_split(&host, None, None).map_err(Refused::Other)?;
        if let Err(why) = self
            .pane_set_kind(&pane, NewPaneKind::Browser, None, None, Some(url), None)
            .await
        {
            let _ = self.pane_close(&pane);
            return Err(Refused::Other(why));
        }
        Ok(pane)
    }

    /// The pane in a space that shows page `page`: the web or plugin pane itself, the plugin pane that
    /// embeds it, or the agent pane whose transcript holds it as a card.
    pub(crate) fn page_host(&self, page: &str) -> Option<String> {
        let shown = self.spaces.lock().unwrap().spaces.iter().any(|s| {
            matches!(crate::spaces::space_find(s, page), Some(PaneKind::Web { .. } | PaneKind::Plugin { page: Some(_), .. }))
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

#[cfg(test)]
mod tests {
    use super::runs_script;
    use std::path::Path;

    #[test]
    fn only_a_type_that_runs_no_script_opens() {
        for inert in ["a.txt", "a.pdf", "a.png", "a.json", "a.csv", "a.md", "a.mp4", "a.rs"] {
            assert!(!runs_script(Path::new(inert)), "{inert} would be refused");
        }
        for active in ["a.html", "a.HTM", "a.xhtml", "a.svg", "a.xml", "a.xsl", "noext", "a.zzqq"] {
            assert!(runs_script(Path::new(active)), "{active} would open as a file page");
        }
    }
}
