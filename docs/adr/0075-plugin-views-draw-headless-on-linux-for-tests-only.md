# ADR-0075: Plugin views draw headless on Linux, for tests only

Superseded by ADR-0076 where it says the headless renderer is for tests only and ships nowhere: `wheeld` ships it and draws panes with it (`pane_render`).

An agent on a Linux machine, where only `wheeld` runs (ADR-0001), has no Mac client to show it what a plugin page looks like. The plugin drawing is its own crate, `clients/gpui/plugin-view` (`wheel-plugin-view`), and the Mac client draws through it. The crate builds on Linux with no AppKit, objc2 or Keychain code in its dependency tree.

What the crate holds is what draws the same on every platform: the WheelUI tree's layout, text, tables, fields, controls and canvas. A trait, `PluginClient`, is what the Mac client implements for the rest: SF Symbols, native embeds (WebView, Terminal, Map, Video, VideoStream, AgentChat and the like), menus, the colour panel and the share sheet. Where a platform gives no implementation, an embed draws a bordered box naming its component and menus, colour panel and share do nothing.

The test harness is `clients/gpui/plugin-view/examples/shot.rs`, built only with the crate's `shot` feature. It reads a page (`.luau`) or a view-tree JSON, draws it in the dark appearance and writes a PNG, through `gpui_wgpu::WgpuHeadlessRenderer`, a `PlatformHeadlessRenderer` on the `zed` mirror's `wheel` branch (ADR-0074) that draws into a texture it owns on whatever Vulkan or GL adapter exists, a software one included. `make -C clients/gpui linux-shots` renders the gallery plugin's page.

This is not a client. The harness opens no window, ships in no app bundle, installs nothing and is not offered as a way to use Wheel; Wheel's clients stay the Mac app and the iPhone app. A Linux shot shows layout and paint of what the crate draws, not the Mac's pixels: the fonts differ, an `Icon` naming an SF Symbol with no Lucide match draws the red warning mark with its name, pictures served by `wheeld` draw blank, and a canvas's `measureText` uses a fixed width per character. A change to how the Mac looks is still checked on the Mac.

A copy of the drawing under the harness would drift from what the Mac draws; a second renderer would draw something other than what ships; a Mac reachable over the network is not always there.
