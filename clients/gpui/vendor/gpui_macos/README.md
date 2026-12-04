# gpui_macos

Copied from Zed's `gpui-embedded-in-gpui` branch at 7bc1c05 (`crates/gpui_macos`, with the repository's `LICENSE-APACHE`). `Cargo.toml` gives every `workspace = true` entry its concrete value from Zed's root `Cargo.toml`.

Two source changes:

- The lock in `validate_menu_item` (`src/platform.rs:1397`). Upstream drops the guard only when the menu item has a GPUI action; otherwise it locks again while still holding the guard, and the main thread waits on itself. The guard is now dropped before the second lock on every path.
- The turning arc (`src/spinner.rs`, called from `src/metal_renderer.rs` in `draw` and `render_to_image`). A quad made by `spinner_mark` draws nothing; after a frame, each gets a `CAShapeLayer` above the Metal layer that the render server turns, masked to what nothing later in the scene paints over, so a turning arc asks for no frames.
