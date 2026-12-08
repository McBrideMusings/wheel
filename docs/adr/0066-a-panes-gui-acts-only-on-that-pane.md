# ADR-0066: A pane's GUI acts only on that pane

A click, key or gesture inside a pane changes that pane and nothing else. No control a pane draws (a plugin pane script's button, an artifact page's link or script, an embedded view) focuses, shows, opens, moves, resizes, closes or redraws another pane, or changes which space or pane a client shows. Anything that opens over the content, such as a lightbox, a sheet or a menu, opens inside the pane's own bounds.

Panes work together through the `wheel` CLI and wheeld's ops, which agents, scripts and a plugin's backend call on purpose; that is where one pane acts on another. The person moves between panes with the client's own controls: the grid, the title row, the sidebar and the command palette.
