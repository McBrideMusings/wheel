//! `pane_data`: the feeds a plugin pane renders from, with their params and values, for a reader
//! that wants the data and not a picture of it. No client has to be attached.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;
use wheel_proto::PaneFeed;

use crate::backends::{Subscription, Update, canonical};
use crate::headless::Page;
use crate::server::AppState;

/// How long one `pane_data` waits, over all its feeds, for backends to send their first values.
const VALUE_WAIT: Duration = Duration::from_secs(30);

/// The feed subscriptions held on connections now, by pane: what clients are drawing from, which
/// a script run from its first state does not show (a filter, a selection, an open detail).
#[derive(Default)]
pub(crate) struct PaneReads(Mutex<HashMap<(String, String), Held>>);

struct Held {
    feed: String,
    params: Value,
    readers: usize,
}

/// One connection's read of a feed for a pane, for as long as it is held.
pub(crate) struct PaneRead {
    state: Arc<AppState>,
    key: (String, String),
}

impl Drop for PaneRead {
    fn drop(&mut self) {
        let mut reads = self.state.pane_reads.0.lock().unwrap();
        if let Some(held) = reads.get_mut(&self.key) {
            held.readers -= 1;
            if held.readers == 0 {
                reads.remove(&self.key);
            }
        }
    }
}

fn read_key(pane: &str, feed: &str, params: &Value) -> (String, String) {
    (pane.to_owned(), format!("{feed} {}", canonical(params)))
}

impl AppState {
    /// Records that a connection reads `feed` for `pane` until the guard drops.
    pub(crate) fn reading(self: &Arc<Self>, pane: &str, feed: &str, params: &Value) -> PaneRead {
        let key = read_key(pane, feed, params);
        self.pane_reads
            .0
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_insert_with(|| Held { feed: feed.to_owned(), params: params.clone(), readers: 0 })
            .readers += 1;
        PaneRead { state: self.clone(), key }
    }

    /// The feeds plugin pane `pane` reads, each with its value: those its script reads when wheeld
    /// runs it from its first state, then any other a connection is reading for the pane now.
    pub(crate) async fn pane_data(self: &Arc<Self>, pane: &str) -> Result<wheel_proto::PaneData, String> {
        let read = {
            let (state, pane) = (self.clone(), pane.to_owned());
            tokio::task::spawn_blocking(move || state.plugin_source(&pane)).await
        };
        let (host, script) = read.map_err(|e| format!("reading the pane's script failed: {e}"))??;
        let page = Page {
            source: script.source,
            modules: script.modules.into_iter().collect(),
            chunk: script.chunk,
            context: host.context(pane),
            feeds: Vec::new(),
        };
        let deadline = Instant::now() + VALUE_WAIT;
        let page = self.answer_feeds(pane, page, Some(deadline)).await?;

        let held: Vec<(String, String, Value)> = {
            let reads = self.pane_reads.0.lock().unwrap();
            let mut held: Vec<_> = reads
                .iter()
                .filter(|((p, _), _)| p == pane)
                .map(|((_, key), h)| (key.clone(), h.feed.clone(), h.params.clone()))
                .collect();
            held.sort_by(|a, b| a.0.cmp(&b.0));
            held
        };
        let mut feeds: Vec<PaneFeed> = page
            .feeds
            .into_iter()
            .map(|(feed, params, answer)| {
                let key = read_key(pane, &feed, &params).1;
                let open = held.iter().any(|h| h.0 == key);
                pane_feed(feed, params, open, answer)
            })
            .collect();
        let listed: Vec<String> = feeds.iter().map(|f| read_key(pane, &f.feed, &f.params).1).collect();
        for (key, feed, params) in held {
            if listed.contains(&key) {
                continue;
            }
            let answer = match self.feed_subscribe(pane, &feed, &params).await {
                Ok((subscription, value, stale, rx)) => first_value(&subscription, value, stale, rx, deadline).await,
                Err(why) => Err(why),
            };
            feeds.push(pane_feed(feed, params, true, answer));
        }
        tracing::info!(%pane, feeds = feeds.len(), "pane data");
        Ok(wheel_proto::PaneData {
            pane: pane.to_owned(),
            plugin: host.plugin,
            plugin_pane: host.entry,
            dir: host.cwd,
            feeds,
        })
    }
}

fn pane_feed(feed: String, params: Value, open: bool, answer: Result<(Option<Value>, bool), String>) -> PaneFeed {
    let (value, stale, error) = match answer {
        Ok((value, stale)) => (value, stale, None),
        Err(why) => (None, false, Some(why)),
    };
    PaneFeed { feed, params, open, value, stale, error }
}

/// The value a subscription holds, or the first one its backend sends before `deadline`.
pub(crate) async fn first_value(
    subscription: &Subscription,
    value: Option<Value>,
    stale: bool,
    mut rx: tokio::sync::broadcast::Receiver<Update>,
    deadline: Instant,
) -> Result<(Option<Value>, bool), String> {
    if value.is_some() {
        return Ok((value, stale));
    }
    match tokio::time::timeout_at(deadline, rx.recv()).await {
        Err(_) => Err(format!("its backend sent no value within {}s", VALUE_WAIT.as_secs())),
        Ok(Ok(Update::Value(value))) => Ok((Some(value), false)),
        Ok(Ok(Update::Stale(value))) => Ok((Some(value), true)),
        Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => Err("the feed closed before it had a value".into()),
        // A patch, or more changes than the receiver holds: the value is in the cell now.
        Ok(_) => {
            let (value, stale, _) = subscription.resync();
            Ok((Some(value), stale))
        }
    }
}
