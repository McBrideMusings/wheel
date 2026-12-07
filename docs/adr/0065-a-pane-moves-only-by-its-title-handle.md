# ADR-0065: A pane moves only by its title handle

In the Mac client a pane's tile and title form one handle, the only part of a grid pane's 30 pt title line that drags the pane, as Rex's pane title does. Under the pointer the handle fills as a 22 pt pill in `surface.control`, the cursor becomes an open hand, and a move glyph (`arrow.up.and.down.and.arrow.left.and.right`) takes the tile's place. A double-click on the title's text names the pane.

Every header control is also an action: it has a command palette entry, a row on the Keyboard Shortcuts sheet, and a key the `keybind` setting can bind or unbind, whether or not the header shows the control. Settings › Pane header decides only what the header shows (Top bar, ⋯ menu or Hidden); hiding a control never removes its action or its key. Split Right (⌘D), Split Down (⇧⌘D), Zoom (⇧⌘↩), the chat/terminal switch (⇧⌘T) and Close (⌘W) have keys by default; the rest start unbound.

The rest of the title line takes no pane action on a left press, a single one or a double one; a right press or a control-click opens the pane's ⋯ menu. Only the zoom button and its action (⇧⌘↩) zoom a pane or put the grid back. A one-pane card's header still moves the card, and on the Agents surface the header still moves the card.

While the sidebar shows, each grid pane's title line sits in the row the traffic lights sit in (ADR-0061), which is the window's title bar. There a press that no control or handle takes moves the window and a double press zooms it, as on the title row. AppKit moves the window from no press of its own: the client's content view claims the whole title bar (`clients/gpui/vendor/gpui_macos/README.md`), and the window moves only where the client calls one helper (`window_drag` in `clients/gpui/src/view/title.rs`), from the transparent strip across the window's top (`title_strip`) and a little window's strip. The strip skips a press on a pane's handle, so a drag on it moves the pane and never the window.

Supersedes ADR-0060's "or off" for a header control.
