---
name: project-design
description: "wheel: how to design or change any element, screen, layout or flow in the Mac (GPUI) and iOS (SwiftUI) apps, the chat transcript, or an artifact page — read DESIGN.md, follow its Layout, Chat and Artifacts rules, render every state in the real app with tools/shots.sh, lint. Read before building or changing anything a user sees in wheel."
---

# wheel — design

The design is [`DESIGN.md`](../../../DESIGN.md) at the repo root. This skill is how to work
against it; it holds no design itself.

1. **Read `DESIGN.md` whole** before the first edit.
2. **Place the work.** A new element follows the `## Layout` rule for its region (title row, grid,
   pane header, composer) and, in a transcript, the `## Chat` rules for its kind of row. A page an
   artifact draws follows `## Artifacts`. Nothing fits → the new rule is added to `DESIGN.md` in
   the same commit.
3. **A new screen, a new flow or a rearranged layout** runs `redesign` on it, with
   `tools/shots.sh` screenshots of the current app as the style anchor. A comp takes its look
   from `DESIGN.md` (`~/.claude/skills/spike/COMP.md`).
4. **Build with the design language.** The clients draw Slate (`## Direction`): a view names a role,
   size or radius from `wheel_gpui_core::design` and an icon by its Lucide name, never a raw colour
   or an SF Symbol name; a screen still on the Racks tokens names those until it moves. A chat size,
   spacing or style is a `chat.*` setting named in `## Chat`, never a literal in a view. An
   artifact page links `.wheel/wheel.css` (source `daemon/src/wheel.css`) and defines no colours.
5. **Render every state**: `tools/shots.sh <surface>` (surfaces `window` and `chat`; the script
   lists their states), then look at each PNG. The hidden app draws in the system's appearance
   only (GPUI has no override), so the other appearance is not rendered. A state the script does not
   reach yet gets added to it in the same change. A state never rendered is not designed.
   A page that will show on the phone is checked at 390 pt first: set its split with
   `wheel pane ratio <split> <share>` until `wheel pane shot` is about 780 px wide, and look at
   every section.
6. **Match a reference.** When the request points at a reference (another app, a screenshot, a
   comp), put each rendered PNG beside it and list every element that differs: placement, size,
   fill, icon, spacing. A difference left is not done. A snapshot draws the app's own content
   only: the traffic lights and any native title bar strip are AppKit's and never appear in it,
   so the window's title-bar setup is read in the code and stated, never assumed from a shot.
7. **Lint**: `.claude/skills/project-design/tools/lint.sh` exits 0.

`tools/shots.sh` needs the GPUI app (`python3 clients/gpui/tools/build.py`, or one named by `WHEEL_MAC_APP`) and
`cargo build`, the same as `project-verify`'s Mac checks, whose `lib.sh` and `mac-lib.sh` it
sources. It runs its own daemon and app and never touches the person's running Wheel.

Done means every state of every touched surface was rendered and looked at (beside the reference, when there is one), `DESIGN.md`
describes what was built, and step 7's lint passes.
