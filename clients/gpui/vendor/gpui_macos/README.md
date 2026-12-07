# gpui_macos

Copied from Zed's `gpui-embedded-in-gpui` branch at 7bc1c05 (`crates/gpui_macos`, with the repository's `LICENSE-APACHE`). `Cargo.toml` gives every `workspace = true` entry its concrete value from Zed's root `Cargo.toml`.

Source changes:

- The lock in `validate_menu_item` (`src/platform.rs:1397`). Upstream drops the guard only when the menu item has a GPUI action; otherwise it locks again while still holding the guard, and the main thread waits on itself. The guard is now dropped before the second lock on every path.
- The turning arc (`src/spinner.rs`, called from `src/metal_renderer.rs` in `draw` and `render_to_image`). A quad made by `spinner_mark` draws nothing; after a frame, each gets a `CAShapeLayer` above the Metal layer that the render server turns, masked to what nothing later in the scene paints over, so a turning arc asks for no frames.
- The screens listed (`MacDisplay::all`, `src/display.rs`) come from `NSScreen.screens`, which includes a sleeping display, so a saved window keeps its screen.
- A new window's rect (`initial_frame`, `src/window.rs`) is relative to the screen it is created on. Upstream adds that screen's origin and AppKit adds it again, so a window on a second display is shown off it and AppKit shrinks it to the primary display.
- The content view answers `_opaqueRectForWindowMoveWhenInTitlebar` with its bounds (`src/window.rs`), so AppKit never moves a window from a press on content drawn under a transparent title bar; the window moves only where the app calls `start_window_move`. Upstream Zed does the same behind its `app_owns_titlebar_drag` option, which this copy predates.
