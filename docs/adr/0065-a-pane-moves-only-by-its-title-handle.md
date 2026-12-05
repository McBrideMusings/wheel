# ADR-0065: A pane moves only by its title handle

In the Mac client a pane's tile and title form one handle, the only part of a grid pane's 30 pt title line that drags the pane, as Rex's pane title does. Under the pointer the handle fills as a 22 pt pill in `surface.control`, the cursor becomes an open hand, and a move glyph (`arrow.up.and.down.and.arrow.left.and.right`) takes the tile's place. A double-click on the title's text names the pane.

Every header control is also an action: it has a command palette entry, a row on the Keyboard Shortcuts sheet, and a key the `keybind` setting can bind or unbind, whether or not the header shows the control. Settings › Pane header decides only what the header shows (Top bar, ⋯ menu or Hidden); hiding a control never removes its action or its key. Split Right (⌘D), Split Down (⇧⌘D), Zoom (⇧⌘↩), the chat/terminal switch (⇧⌘T) and Close (⌘W) have keys by default; the rest start unbound.

The rest of the title line does nothing on a left press, a single one or a double one; a right press or a control-click opens the pane's ⋯ menu. Only the zoom button and its action (⇧⌘↩) zoom a pane or put the grid back. A one-pane card's header still moves the card, and on the Agents surface the header still moves the card.

While the sidebar shows, each pane's title line sits in the row the traffic lights sit in (ADR-0061), where a press is read as a press on the window's title bar. A drag that a whole title line started turned that press into a pane drag, and a release above the window put the pane in a new little window. With only the handle dragging, a press on the empty part of the title line cannot move a pane.

Supersedes ADR-0060's "or off" for a header control.
