//! What each attached client shows (ADR-0022).
//!
//! wheeld keeps no active space and no focused pane. A client shows what it likes, per window,
//! and reports each change with `view`; the daemon holds the latest report per connection and
//! window for `client_ls`, drops them when the connection closes, and never sends one client's
//! view to another.

use std::net::SocketAddr;
use std::sync::Mutex;

use wheel_proto::{ClientInfo, WindowView};

use crate::server::{AppState, Caller};

/// The views connections reported, in connection order.
#[derive(Default)]
pub(crate) struct Views {
    by_connection: Mutex<Vec<(SocketAddr, String, Vec<WindowView>)>>,
}

impl Views {
    /// Record `view` for its window on the connection from `peer`, named `client`. A view that
    /// shows nothing drops the window. Returns the panes the window showed before and shows now,
    /// whose "last shown" moment this report changes.
    pub(crate) fn report(&self, peer: SocketAddr, client: String, view: WindowView) -> Vec<String> {
        let mut all = self.by_connection.lock().unwrap();
        let at = match all.iter().position(|(p, _, _)| *p == peer) {
            Some(at) => at,
            None => {
                all.push((peer, client.clone(), Vec::new()));
                all.len() - 1
            }
        };
        all[at].1 = client;
        let windows = &mut all[at].2;
        let mut changed: Vec<String> = windows
            .iter()
            .filter(|w| w.window == view.window)
            .filter_map(|w| w.pane.clone())
            .collect();
        changed.extend(view.pane.clone());
        windows.retain(|w| w.window != view.window);
        if view.session.is_some() || view.space.is_some() || view.pane.is_some() {
            windows.push(view);
        }
        if windows.is_empty() {
            all.remove(at);
        }
        changed
    }

    /// The connection closed: its windows are gone. Returns the panes they showed.
    pub(crate) fn gone(&self, peer: SocketAddr) -> Vec<String> {
        let mut all = self.by_connection.lock().unwrap();
        let panes = all
            .iter()
            .filter(|(p, _, _)| *p == peer)
            .flat_map(|(_, _, windows)| windows.iter().filter_map(|w| w.pane.clone()))
            .collect();
        all.retain(|(p, _, _)| *p != peer);
        panes
    }

    /// Whether any window of any client shows `pane` now.
    pub(crate) fn shows(&self, pane: &str) -> bool {
        self.by_connection
            .lock()
            .unwrap()
            .iter()
            .any(|(_, _, windows)| windows.iter().any(|w| w.pane.as_deref() == Some(pane)))
    }

    /// What every window of every client shows now: its space and pane, as reported.
    fn shown(&self) -> Vec<(Option<String>, Option<String>)> {
        self.by_connection
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(_, _, windows)| windows.iter().map(|w| (w.space.clone(), w.pane.clone())))
            .collect()
    }

    pub(crate) fn list(&self) -> Vec<ClientInfo> {
        self.by_connection
            .lock()
            .unwrap()
            .iter()
            .map(|(peer, client, windows)| {
                let mut windows = windows.clone();
                windows.sort_by(|a, b| a.window.cmp(&b.window));
                ClientInfo {
                    client: client.clone(),
                    connection: peer.to_string(),
                    windows,
                }
            })
            .collect()
    }
}

impl AppState {
    /// What a connection is called in `client_ls`: `mac` for the Mac app, the device's name for a
    /// paired device, else `local`.
    pub(crate) fn client_name(&self, peer: SocketAddr, caller: &Caller) -> String {
        match caller {
            Caller::Device(id) => self.devices.name(id).unwrap_or_else(|| id.clone()),
            Caller::Local if self.mac_apps.is_app(peer) => "mac".to_string(),
            Caller::Local | Caller::Child(_) => "local".to_string(),
        }
    }

    /// The id of the session that holds space `space`.
    pub(crate) fn session_id_holding(&self, space: &str) -> Option<String> {
        let spaces = self.spaces.lock().unwrap();
        let at = spaces.session_holding(space)?;
        Some(spaces.sessions[at].id.clone())
    }

    /// The spaces some client's window shows now: the space a window names, else the one holding
    /// the pane it names.
    pub(crate) fn shown_spaces(&self) -> std::collections::HashSet<String> {
        let shown = self.views.shown();
        let spaces = self.spaces.lock().unwrap();
        shown
            .into_iter()
            .filter_map(|(space, pane)| {
                space.or_else(|| {
                    let at = spaces.holding(pane.as_deref()?).ok()?;
                    Some(spaces.spaces[at].id.clone())
                })
            })
            .collect()
    }

    /// Every client's reported views, with a space or pane that no longer exists left out of its
    /// window and a window's session read from the space it shows now.
    pub(crate) fn client_list(&self) -> Vec<ClientInfo> {
        let mut clients = self.views.list();
        let spaces = self.spaces.lock().unwrap();
        for client in &mut clients {
            for window in &mut client.windows {
                if window.space.as_deref().is_some_and(|s| spaces.index(s).is_err()) {
                    window.space = None;
                }
                if window.pane.as_deref().is_some_and(|p| spaces.holding(p).is_err()) {
                    window.pane = None;
                }
                window.session = window
                    .space
                    .as_deref()
                    .and_then(|s| spaces.session_holding(s))
                    .map(|i| spaces.sessions[i].id.clone());
            }
        }
        clients
    }
}
