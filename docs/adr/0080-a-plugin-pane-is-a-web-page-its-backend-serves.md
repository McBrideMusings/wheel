# ADR-0080: A plugin pane is a web page its backend serves

Superseded by ADR-0081 where it says `wheeld` draws no plugin page: it pictures one with the machine's Chromium.

A plugin is a folder with a manifest, pages and an optional backend. A pane names a page. A plugin with a backend serves its own pages and data over HTTP on a local port `wheeld` assigns; `wheeld` starts and supervises the backend and proxies that port to the pane behind the client token, so the page loads on the Mac, on the iPhone and from a remote machine with no other open port. A page and its backend talk with plain web requests: Wheel defines no protocol between them and no components.

The backend still speaks Wheel's JSON-RPC to `wheeld` (ADR-0041) for the actions an agent may call (ADR-0045) and for what the plugin needs approved.

An artifact is a page made on request with no backend, kept or thrown away. Anything meant to stay is a plugin. Both are served the same way and both may link the files under `.wheel/`: the stylesheet, the page scripts and the behaviour script (a sheet, a row that swipes, a picture that zooms). `wheeld` reads those files from a folder on disk, written from its built-in copy when the folder is missing and never overwritten after, so an edit reloads every page with no build and no restart. A new artifact's starter page links them. Nothing is injected into a page.

Wheel has no Luau VM, no pane scripts and no page components. The agent pane's footer and the usage strip are client views drawn from data.

This supersedes ADR-0041's pane scripts and its feeds as what a pane draws from, and ADR-0029, ADR-0031, ADR-0038, ADR-0047 and ADR-0052. It supersedes ADR-0075 and ADR-0076 for plugin panes: `wheeld` draws no plugin page itself. It restores the proxy of ADR-0026. A view (ADR-0064) names a page as a pane does. A plugin that fills an agent pane's footer or the usage strip gives items from a feed, or a command prints text (ADR-0035). ADR-0053's `VideoStream` stands until what a page uses for a live stream is decided.

Why: every component, and every fault in one, was written twice, for GPUI and for SwiftUI. A 2,500-row table took the same 30 to 60 ms an event as a Luau pane and as a plain page, so the script runtime bought no speed, and a pane script stopped at 100,000 values a flush.
