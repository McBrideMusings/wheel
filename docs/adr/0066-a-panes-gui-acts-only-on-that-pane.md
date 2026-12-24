# ADR-0066: A pane's GUI acts only on that pane

A click, key or gesture inside a pane changes that pane and nothing else. No control a pane draws (a plugin pane script's button, an artifact page's link or script, an embedded view) focuses, shows, opens, moves, resizes, closes or redraws another pane, or changes which space or pane a client shows. Anything that opens over the content, such as a lightbox, a sheet or a menu, opens inside the pane's own bounds.

One exception: a link a pane draws (a plugin's `Link`, a link in its Markdown text, a link on an artifact page) opens as a link in an agent's chat does. By default it opens in a browser pane beside the pane it was clicked in; with `links.open` set to the system's app, or `links.modifier` held, it opens in the system's default app instead. A link to a file in an agent's chat opens in a Files pane beside it (ADR-0068). A link in a window row or a full-window view, which draw in no pane, opens in the system's default app.

Panes work together through the `wheel` CLI and wheeld's ops, which agents, scripts and a plugin's backend call on purpose; that is where one pane acts on another. The person moves between panes with the client's own controls: the grid, the title row, the sidebar and the command palette.
