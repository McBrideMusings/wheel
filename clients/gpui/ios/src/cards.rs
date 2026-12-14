//! Cards in an agent's transcript, as `apple/iOS/Sources/ChatCard.swift` draws them: drawn by
//! `wheel_views::cards`, the Mac's own cards too. A pane card's Open shows the pane; an artifact
//! card's link opens its page in a sheet.
use crate::{
    app::{Phone, Route},
    sheet::Sheet,
};
use gpui::{Context, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _, div};
use wheel_gpui_core::{header, racks, racks::Hands};
use wheel_proto::CardRef;

impl Phone {
    /// The row for `card`, row `ix` of a chat of `server`.
    pub(crate) fn card_row(&self, server: usize, ix: usize, card: &CardRef, cx: &mut Context<Self>) -> gpui::Div {
        let Some(remote) = self.remotes.get(server) else { return div() };
        match card {
            CardRef::Pane { pane } => {
                let found = remote.layout.spaces.iter().find_map(|s| s.all().find(|l| &l.id == pane).map(|l| (s, l.clone())));
                let Some((space, leaf)) = found else {
                    log::info!("wheel-ios: card row {ix}: pane {pane} closed");
                    return wheel_views::cards::closed_card(pane);
                };
                let (space_id, target) = (space.id.clone(), pane.clone());
                let open = wheel_views::cards::open_button(format!("card open {ix} {pane}"), Hands::Touch).on_click(cx.listener(move |this, _, _, cx| {
                    log::info!("wheel-ios: card: open pane {target}");
                    let page = this.remotes.get(server).and_then(|r| r.space(&space_id)).and_then(|s| Phone::pages(s).iter().position(|l| l.id == target));
                    match page {
                        Some(page) => this.show(Route::Space { server, space: space_id.clone(), page }, cx),
                        // A backgrounded pane opens on the tray page.
                        None => {
                            let page = this.remotes.get(server).and_then(|r| r.space(&space_id)).map_or(0, |s| Phone::pages(s).len());
                            this.show(Route::Space { server, space: space_id.clone(), page }, cx);
                            this.tray_open = Some(target.clone());
                            this.sync_agents();
                        }
                    }
                }));
                let pane_agent = leaf.agent.as_deref().filter(|_| leaf.kind == "agent");
                let perm = pane_agent.and_then(|a| remote.perms.iter().find(|p| p.agent == a)).map(|p| p.title.as_str());
                let transcript = pane_agent.and_then(|a| self.chats.get(&crate::app::plugin_key(server, a))).map(|c| &c.transcript);
                let body = wheel_gpui_core::transcript::card_body(perm, transcript, leaf.status.as_ref(), wheel_views::cards::REPLY_LINES);
                let tile = self.tile_source().div(header::tile(&leaf), 16., 4., 7., cx).into_any_element();
                wheel_views::cards::pane_card(tile, format!("{} · {}", crate::space::pane_name(&leaf), space.name), open.into_any_element(), &body)
            }
            CardRef::Artifact { id, name, scope, space } => {
                let icon = self.symbol("doc.richtext", 15., racks::ACCENT);
                let sheet = Sheet::Artifact { server, id: id.clone(), name: name.clone(), scope: scope.name().to_owned(), space: space.clone() };
                div().child(wheel_views::cards::artifact_link(format!("card link {id}"), icon, name, scope.name()).on_click(cx.listener(move |this, _, _, cx| {
                    this.open_sheet(sheet.clone(), cx);
                    cx.notify();
                })))
            }
            CardRef::Unknown => wheel_views::cards::unknown_card(),
        }
    }
}
