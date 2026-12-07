# ADR-0047: A plugin pane embeds an artifact with WebView{artifact}

A pane script shows an artifact inside its page with `ui.WebView{artifact = <name>, height?}`: the artifact's page as a web pane shows it, its `.wheel/wheel.css`, `.wheel/lightbox.js` and `.wheel/client.js` included, reloading when its files change.

`WebView` takes it, not a new component. The view is the same web view, as wide as it is offered and `height` points tall, with the same notes; only where the page comes from differs, and ADR-0031 adds a component only when nothing existing can carry it. A `WebView` naming both `url` and `artifact` draws a note.

`height = "content"` makes an artifact's view as tall as its document. Each client runs the script in WheelUI's `EmbedSize.swift` in the page, which posts the height of the document's root box at load and on every resize; the view takes that height (160 until the first post) and never scrolls inside itself, so a scroll over it scrolls the pane. An embedded artifact's web view draws no background of its own, so the page's CSS decides whether the pane shows through. A ZStack's layers over a `WebView` draw over the page and take its clicks: the Mac, whose web views sit above GPUI's drawing, cuts those layers' rects out of the view.

A client holds a page and a web view only for the `WebView{artifact}`s near the screen, within one body height above or below it, and asks wheeld again when one comes back; the Mac counts that from where the view last drew, the iPhone from its lazy list. A long feed of embedded pages keeps a few web views alive, not one per card.

The page is an artifact card's page under another owner. The client sends `plugin_embed {pane, artifact}` for the plugin pane showing it. `wheeld` refuses a pane that shows no plugin and a name the pane's space cannot resolve, resolving it as `wheel artifact` does (project, then machine, ad hoc artifacts included). Otherwise it keeps a page id for it beside the cards' (`page_artifact` looks in both), runs `show_artifact` on it as for a web pane, and replies with the id and the scope the name resolved in. So the page is served at `/artifacts/<id>/` behind the token, watched and refreshed, and `pane_reload` names the id, with no second route, watch or store. The same pane and artifact get the same id. A plugin pane keeps the 16 pages it asked for last, since each holds two folder watches and a feed of posts names many; the pages end when the pane closes or shows something else.

Each client loads the id through the page scheme it already has for web panes, asks for the page, shows it, reloads it, and asks again on each new connection, since a restarted `wheeld` knows no old id: the iPhone through WheelUI's `ArtifactEmbeds` and `paneEmbed`, the Mac in GPUI (ADR-0056).

The client relies on the new op, so `PROTOCOL_VERSION` and `ServerProtocol.current` go to 46 together.
