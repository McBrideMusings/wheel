---
name: project-perf
description: "wheel: the cost scenarios (chat, live, spaces, hidden turns, layout, build, plugin keystroke, plugin components) a diff must run after project-verify, and the limits that fail it."
---

# Performance

What Wheel may cost, measured in the real Mac app against its own wheeld and the fake agent.
A pass runs the scenario for every area its diff touches, after `project-verify`; the swarm lead runs
both after each landing. A check over its limit fails the pass. On a loaded machine (`uptime`
load average over the core count) rerun the scenario once before counting a failure, and report
both runs.

The chat, spaces, long chat, hidden turns and layout scripts need `python3 clients/gpui/tools/build.py release`, start their own
daemon and the GPUI app (hidden with `WHEEL_HIDDEN=1`, with its own `HOME`), and touch nothing of the person's running
Wheel; `--live` only reads the running one. Each records with the app's `POST /metrics?action=start|stop`
(`clients/gpui/src/view/metrics.rs`). `WHEEL_SHOTS=<dir>` keeps each table.

| Scenario | Run | Diff that needs it |
| --- | --- | --- |
| chat | `bash .claude/skills/project-verify/tools/perf-chat.sh` | anything under `clients/gpui`; a daemon change to agents, files, links or artifacts |
| live | `bash .claude/skills/project-verify/tools/perf-chat.sh --live` | every client deploy, against the installed app and running wheeld |
| spaces | `bash .claude/skills/project-verify/tools/perf-spaces.sh` | anything under `clients/gpui`; a change to how spaces, the sidebar or a window draw |
| heavy space | `bash .claude/skills/project-verify/tools/perf-heavyspace.sh` | a change to what a frame does when a space is first shown or shown again: native views, terminals, agent attach, pane bodies |
| long chat | `bash .claude/skills/project-verify/tools/perf-longchat.sh` | anything under `clients/gpui` that changes how the transcript lays out, wraps or caches rows; a change to how a window resizes |
| hidden turns | `bash .claude/skills/project-verify/tools/perf-hidden-turns.sh` | anything that animates or ticks in `clients/gpui`; a change to how a hidden space is hidden |
| idle panes | `bash .claude/skills/project-verify/tools/perf-idle-panes.sh` | anything under `clients/gpui` that notifies the `Client` or changes what an agent chat shows |
| dictation | `bash .claude/skills/project-verify/tools/perf-dictation.sh` (needs the downloaded speech models) | anything under `clients/gpui/src/speech` or that draws while dictation records |
| voice | `bash .claude/skills/project-verify/tools/perf-voice.sh` (needs the downloaded voice models) | anything under `clients/gpui/src/speech`, `clients/gpui/src/view/voice.rs`, or what redraws while voice mode is on |
| terminal print | `bash .claude/skills/project-verify/tools/perf-terminal-output.sh` | anything that notifies the `Client` from a stream or a timer; how a terminal's output redraws the window |
| layout | `bash .claude/skills/project-verify/tools/grid-motion.sh` | anything under `clients/gpui`; a change to spaces or terminals |
| build | `bash .claude/skills/project-verify/tools/perf-build.sh` | a test that runs cargo, a change to `Cargo.toml`, `.cargo/config.toml` or a build script |
| transcript links | `python3 clients/gpui/tools/check.py` (its `chat_links` step; `target/check/links-cost.json`) | `clients/gpui/src/chat_links.rs`, `clients/gpui/src/view/links.rs`, or how the GPUI transcript caches and measures rows |
| terminal output | `cargo test -p wheeld --release --lib program_status::tests::scan_throughput -- --ignored --nocapture` | `daemon/src/program_status.rs`, or how `daemon/src/pty.rs`'s reader thread handles output |
| plugin keystroke | `bash .claude/skills/project-verify/tools/perf-plugin.sh` | anything under `apple/WheelUI/Sources/WheelUI/Plugin` or `Components`, `apple/WheelLuau`, or `clients/gpui/src/view/plugin*.rs` |
| plugin components | `bash .claude/skills/project-verify/tools/perf-components.sh` | anything under `clients/gpui/plugin-view`; a change to how the client draws or lays out a plugin page |
| plugin page | `bash .claude/skills/project-verify/tools/perf-plugin-page.sh` (limit: under 10 ms added to the median request with 43 packages in the project; 3.5 ms measured with a debug `wheeld`) | `daemon/src/plugin_pages.rs`, `daemon/src/proxy.rs`, or how `daemon/src/plugins.rs` finds a package |
| canvas drag | `cargo test -p wheel-luau --release --test canvas_perf -- --ignored --nocapture` (limit: median under 4 ms per pointer event over 500 rounded rectangles with text; 2.7 ms measured, 8.4 ms before the command list read by position) | `clients/gpui/luau/src/lib.rs` `to_json`, `clients/gpui/luau/src/ui.luau`'s recorder, `clients/gpui/luau/src/canvas.rs` |
| chat layout | `cargo test -p wheel-chat --test layout_cost`, then `make chat-lib && swift test --package-path apple/WheelKit --filter aLongTranscriptCostsLittleMoreThanCopyingItsRows` | anything under `chat/`; how WheelKit hands transcript rows to it (`ChatRows.swift`, `AgentChat.rebuildItems`) |

## chat

Six spaces, each an agent pane of 40 replies (headings, a found path, a missing path unique to
the reply, a link, code, a table) and a terminal. After launch it reads the app's CPU once a
second; then, for 36 s, the agent on screen replies every 2 s while `POST /agent/typing` types
ten characters a second into its composer. wheeld's `status` `requests` (`<client> <op>` counts
since start) gives the app's own requests. Each reply also names a file of its own that exists; after the
activity, 70 s with no replies and keys typed counts the file lookups (`mac file_peek` and `mac file_watch`), since
wheeld watches a found file and the app does not ask about it again.

| Measure | Limit | Now (4 spaces of 3 replies) | Target |
| --- | --- | --- | --- |
| seconds until CPU under 10% after connecting | 30 | 1 | 10 (wheel-652w) |
| idle CPU, mean of 10 s | 5% | 0.3% | |
| CPU while typing and replying, mean of 20 s | 10% | 4.1% (6 spaces of 40 replies: 4.4%) | |
| app requests per reply, `mac log` left out | 3 | 6 spaces of 40 replies: 1.7 (all `file_watch`) | |
| file lookups in 70 s with no replies | 5 | 6 spaces of 40 replies: 0 (44 when found files are asked about again each sweep) | |

A client that asks again on every redraw shows in requests per reply: the reply-link code
before its fix read 78.

`--live` takes two readings from the installed app over 60 s while you use it: under 10% of one
core, and under 120 file lookups (`mac file_peek` and `mac file_watch` in `wheel status --json` `requests`) a minute.

## spaces

Sixteen spaces, each an agent pane of 40 replies and a terminal, the last on screen: four sidebar toggles, then 2.5 s
of window resize, then, with the sidebar open, 4 s idle and eight switches among the first four spaces (`POST
/spacetap`, what a click on a sidebar row runs), then the same eight through the title row's tabs (`POST
/title?id=tab-<space>`), every request with `quiet=1`. Before the switches the second space's transcript is scrolled to
its top (`POST /pane/scroll`); `/state` `panes.<p>.scroll` must read the same after all sixteen. A hidden space stays
mounted and must cost nothing when the grid changes size.

| Measure | Limit | Now (16 spaces of 40 replies) |
| --- | --- | --- |
| panes of a hidden space that draw their body, sidebar toggles or window resize | none | none |
| terminal resizes, four sidebar toggles | 8 | 4 |
| four sidebar toggles, duration | 5 s | 3.5 s |
| eight switches, row taps and tab presses: each switches the space | 8 | 8 |
| press to the end of the frame that shows the space, row taps and tab presses | 17 ms | 4-9 ms |
| worst frame, eight switches each way (`BIG=<n>`: 100 ms) | 50 ms | 9 ms (`BIG=300`: 7 ms) |
| a transcript scrolled to its top, after sixteen switches | same top, offset, not following | same |
| a browser pane's native view after the switches: hidden spaces', the shown space's | hidden, shown | hidden, shown |

A switch's frame is mostly text shaping. GPUI keeps a shaped line only into the next frame, so gpui_macos's
`layout_line` keeps lines across frames (two generations of 8192) and a space shown again shapes none of the lines it
showed before. A file link's answer moves only its directory's transcripts (`LinkState::generation_in`), and the
NSWindow title is set after the frame paints.

The shown agent pane draws its body again on every frame its size changes, since GPUI caches a pane's body per size
(`Bodies::draws` counts the cache misses): 8 bodies for the toggles' 8 frames, 302 for the resize's 302. A count of
bodies therefore grows with the frames the motion takes, and the check names the panes instead: any pane outside the
shown space in `.bodies` fails it. Idle 4 s with the sidebar open draws 0 frames; eight switches cost the main thread
64-70 ms.

## heavy space

`perf-heavyspace.sh`: a light space and a heavy one (4 agent panes of 120 replies, 3 terminals of 20,000 lines, 3 plugin panes, 4 browser panes, 1 artifact pane), the light one on screen. It records the first switch to the heavy space and eight switches between the two (`POST /spacetap`), and prints the app log's slow-frame lines, which name the costliest stages of a slow render (`sync_native 90`). A WKWebView costs the main thread 25 to 110 ms to make, so a frame makes one native view and the next frame the next. A page loads when its space is first shown, so the script counts the app log's `native browser view opened` lines: none before the first switch, one per pane after it.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| first show of the heavy space, press to frame | 100 ms | 70-80 ms (load average 17 to 70) | 148-188 ms (every browser pane's view made in the switch frame) |
| eight switches, press to frame | 100 ms | 3-30 ms | |
| web views of a space never shown, idle | none | none | every one (a page held for every pane) |
| views made by a later switch | none | | |

## long chat

`perf-longchat.sh`: one space of two agent panes side by side, each holding `TURNS` long turns (default 24: a heading,
`PARAS` paragraphs of wrapping prose (default 12), a list, code and a table) and the fake agent's echo of each, through
2.5 s of window resize (`POST /measure/sweep`, `quiet=1`). Every row wraps again at every width, so a transcript that
lays out rows off screen costs time in proportion to its length; the GPUI transcript is a `list` that lays out only
the rows it shows, and the frame time stays flat as the transcript grows.

| Measure | Limit | Now (24 turns of 12 paragraphs) | `TURNS=200 PARAS=30` |
| --- | --- | --- | --- |
| frames the resize draws | over 30 | 301 | 304 |
| frames over 34 ms | 10 | 0, max 7.2 ms | 0, max 8.9 ms |
| widths at which each conversation draws, of 151 | over 75 | 150 | |
| p95 frame | under 17 ms | 3.8 ms (mean 2.0) | 4.8 ms (mean 2.5) |

## hidden turns

Six spaces, each an agent pane; five hidden ones hold a turn whose tool runs for 300 s, the sixth is on screen and
idle. A hidden space stays mounted, so whatever animates in it would redraw the window every frame unless it stops.
The script records 4 s idle with the sidebar rows' working marks turning and 4 s with them off
(`status.dots` without `working`), and requires that no pane of a hidden space drew its body in either. It then shows a
space with a running turn for 4 s: its arcs turn in Core Animation layers (`gpui_macos`'s `spinner.rs`), so the window
draws no frames for them (the running line's shimmer is layers too, `gpui_metal`'s `shimmer.rs`), and `/state` `spinners` must list the pane header's arc, and with the sidebar open an arc for
each hidden running turn. Then `ROUNDS`
rounds (default 8) each tap a space with the sidebar open (`POST /spacetap`) and show another with it closed (`POST
/focus`), and require `/state` `.sidebar.rows` to list every space and `.active` to be the space asked for.

| Measure | Limit | Now (4 spaces, 3 running, 1 round) |
| --- | --- | --- |
| idle 4 s main-thread CPU, working marks turning | 400 ms | 1 ms, 0 frames |
| idle 4 s main-thread CPU, working marks off | 250 ms | 3 ms |
| panes of a hidden space that draw their body, either idle recording | none | none |
| frames in 4 s idle with a running turn on screen | 12 | 4, one a second for the elapsed times (46 with the running line's shimmer redrawing) |
| switch rounds that lose a sidebar row or show another space | 0 | 0 |

## idle panes

`perf-idle-panes.sh`: three agent panes of 20 replies side by side and 12 more spaces of one agent pane each. It types
ten characters a second into the first chat for 8 s, sends it six messages, then leaves it alone. A change draws again
the chats it reaches (`clients/gpui/src/view/redraw.rs`): `cx.notify()` on the `Client` says anything may have changed
and draws every chat, `redraw_agent` draws the chats that show one agent, `redraw` draws none. The second half checks
what must reach a chat from outside it: the agent a card names replies, is renamed and asks for permission, and a chat
setting changes. A chat draws in two halves, counted apart in `/metrics`: its message box and footer (`bodies`) and
its conversation (`conversations`).

| Measure | Limit | Now | Broken (every change notifies the `Client`) |
| --- | --- | --- | --- |
| draws of the conversation above the box typed into, 80 keys | 5 | 4 | 78 |
| draws of each chat beside the one typed into, 80 keys | 5 | 3 | 78 |
| draws of each chat beside the one that replies, six replies | 48 | 40 of 104 frames | 104 |
| chats a carded agent's reply, name or request, or a chat setting, fails to draw | 0 | 0 | |

## dictation

`perf-dictation.sh`: three agent panes of 20 replies side by side, dictation recording into the first one's
composer with a `say` clip for the microphone, read for 8 s. The level arrives about ten times a second; it and the
words draw only the foot of the chat that records (`Client::redraw_speech`).

| Measure | Limit | Now | Broken (every level notifies the `Client`) |
| --- | --- | --- | --- |
| frames in 8 s | at least 40 | 83 | 83 |
| draws of each chat beside the recording one | 5 | 0 | 83 |
| main-thread CPU, 8 s | 1200 ms | 187 ms | 387 ms |

## voice

`perf-voice.sh`: three agent panes of 20 replies side by side, voice mode on the first. It reads 8 s of listening to a
silent microphone, then 2 s of thinking, where the waveform ripples on a timer. A change of level draws only the foot
of the chat voice mode is in.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| draws of each chat beside voice mode, 8 s of listening | 5 | 1 | 32 (every redraw notifies the `Client` while voice is on) |
| frames in 2 s of thinking | 10 to 36 | 25 | 1 (a frame asked for on every redraw never comes: a hidden window has no display link) |
| draws of each chat beside voice mode, thinking | 5 | 0 | |
| draws of the conversation above the waveform, thinking | 5 | 1 | |
| main-thread CPU, 2 s of thinking | 400 ms | 69 ms | |

## layout

`grid-motion.sh`: a 2x2 grid of terminals through 2.5 s of divider drag, four zoom toggles and 2.5 s of window resize
(`POST /measure/sweep`, which holds the live-resize state for the sweep and lets go only after the window is back at
its starting size and has drawn once), each recorded by `POST /metrics`. A GPUI frame's time runs from the start of
`render` to the end of paint. A window that has never been shown has no display link, so a hidden app draws a frame
only after a `notify` or a sweep step's draw, and the zoom runs on a 16 ms clock instead.

| Measure | Limit | Now |
| --- | --- | --- |
| frames the drag draws | over 30 | 320, mean 2.6 ms, max 9.8 ms |
| pane bodies, divider drag | 4 | 0 |
| terminal resizes, divider drag | 4 | 0 |
| terminal resizes, four zoom toggles | 4 | 4 |
| zoom duration, normal and `WHEEL_SLOW_ANIMATIONS=4` | 220 ms and 880 ms | 220 and 880 |
| terminal resizes, window resize | 4 | 0 |
| window resize frames over 34 ms | 10 | 0 of 302, max 4.2 ms |

A sweep that let go before AppKit applied its last size sent each terminal one grid and then another (`[77,19]`,
then `[78,19]`): 8 resizes for 4 terminals.

## build

`perf-build.sh` runs one `wheel-cli` integration test and `cargo build` once each to fill the
target, then the same test, `cargo build`, `cargo build -p wheel-commands` and `cargo build -p wheeld`,
counts the crates those last four compile, and counts the `libwheeld` and `libclap` rlibs the run wrote. The `cli` tests build the fake agent with an inner
`cargo build` (`fake_agent()` in `cli/tests/cli.rs`); a variable Cargo sets for the test process
reaching that build makes a build script see a changed environment, and the two builds then
recompile each other's crates on every run.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| crates the test run compiles | 0 | 0 | 15 (ring, rustls, rcgen, ureq, wheeld …: `CARGO_MANIFEST_DIR` passed on) |
| crates the build after it compiles | 0 | 0 | 7 |
| crates `cargo build -p wheel-commands` then `-p wheeld` compile after it | 0 | not yet measured | |
| `libwheeld` and `libclap` rlibs the run writes | 1 each | 1 and 1 | 5 and 4 in the main checkout's `target/debug/deps` |

Every build compiles each dependency with one set of features because every workspace member
depends on `workspace-hack` (cargo-hakari, `.config/hakari.toml`). After adding or changing a
dependency, run `cargo hakari generate && cargo hakari manage-deps --yes`; `make vet` fails while
the hack is out of date. `wheel-proto` and `wheel-plugin-sdk` stay out of it: the GPUI client and
plugins in other repos depend on them by path and would compile the daemon's tree.

## transcript links

The GPUI transcript caches each reply's linked blocks and each row's height under one links
generation (`LinkState::generation`); a move makes every reply's links again and measures every
row of every agent column from the first. After the `chat_links` step's clicks, the hidden check
sets a split to the ratio it has (a layout broadcast that changes no pane's chip) and sends a
second message naming the same file and pane, then reads `/state` `links` before and after.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| generation moves, two layout broadcasts and one turn | 0 | 0 | 8 (a move on every layout and every repeated file answer) |
| columns measured again from the first row, same | 0 | 0 | 8 |
| replies whose links were made again, same | | 1 (the new reply) | 24 |

## terminal output

Every chunk a terminal's program writes goes through the reader thread's scan for OSC 7501, OSC 9;4, OSC 133 A
and `ESC c` (`program_status::Scanner`) before the screen sees it, so the scan's speed caps how fast a terminal can
print. The test feeds 64 MB in 16 KB chunks, once as plain lines with no escape and once dense with colour
escapes, and prints MB/s for each.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| plain output, MB/s | over 2000 | 3554 | 920 (Ground read a byte at a time with a per-byte allocation, no ESC search) |
| output dense with colour escapes, MB/s | over 300 | 1491 | |

## plugin keystroke

`perf-plugin.sh` (needs `clients/gpui/tools/build.py dev` and `cargo build -p wheeld -p wheel-cli -p wheel-commands`) opens
the `rows` fixture plugin's pane (`tools/fixtures/plugins/rows`: 2,500 generated rows, a bound view) in the hidden GPUI
app against its own wheeld, waits one idle second, types "w" to "wheel" into the search field and clears it, then presses a status box five times.
Per event it prints the Luau `update` and `view` ms (for a bound pane, `view` is the flush of what the event made
stale), the reconcile ms, the view-tree nodes written, the whole `view` runs (`perf.renders`), and, in the second
after it, the frames GPUI drew the pane in and the nodes and Table cells those frames built (the plugin op's
`perf.frames`, `perf.built` and `perf.cells`, counted per pane). GPUI builds the whole page on every frame it draws the
pane, so frames times the page's built nodes is an event's drawing work; a pane that redraws on its own shows as frames
in the idle second. It fails an event over the limits. Times follow the machine's load; the limits are counts, which do
not.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| whole `view` runs per keystroke or press | 0 | 0 | 1 (a pane that builds its whole view per event) |
| Luau ms per keystroke or press (printed, not a limit) | | 27-57 over 2,500 rows | |
| view-tree nodes written per keystroke or press, past one per row the event adds (a row that comes back is a new node) | 20 | 0-1 | 96 (every component rewritten each render) |
| frames drawn in the second after an event, idle included | 8 | idle 3, keystroke 5, press 4-5 | |
| nodes built in the second after an event | 400 | idle 18, keystroke 30, press 24-30 | |

## plugin components

`perf-components.sh` (needs `clients/gpui/tools/build.py release`) opens the
`stress` fixture plugin's pane (`tools/fixtures/plugins/stress`: a heavy version of every component) in the hidden GPUI
app against its own wheeld, and for each name in `COMPONENTS` presses a button ten times that changes its data. It takes
each press's worst frame and judges the median of the ten; a name with no heavy version and no exemption fails, and so
does a pane that drew nothing. An empty page is measured first, and the run is refused when that is over the limit.
A component over the limit is fixed or filed, never given less data.

| Measure | Limit | Broken |
| --- | --- | --- |
| median worst frame per component | 16.7 ms | Canvas with every fill swept top to bottom |

## chat layout

The iPhone relays a chat out each time a call or a message arrives: every row, its diffs' text
included, crosses to the shared chat library (`chat/`, ADR-0067) and folds there. Both tests build
finished turns (a message, a thought, ten calls of which five edit a file, a reply) and count work,
not time, so the machine's load does not change the answer.

`chat/tests/layout_cost.rs` counts the bytes one `layout_items` call allocates. WheelKit's test
counts the instructions of the whole path, `layoutItems(rows: rows.map(\.chatRow), ...)`, on 150
turns editing 80-line files, against one `workEntries` call that copies the same rows through the
library and does no layout; it prints both counts.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| bytes for 80-line edits against 1-line edits | equal | 0.5 MB and 0.5 MB | 26.6 MB (every edit's diff computed to decide whether a turn gets an edits card) |
| bytes for 150 turns against 15 turns | 15 times | passes | |
| instructions for the whole path against copying its rows | 2 times | 0.95 times | 8 times (each diff's lines split and rejoined in `ChatRows.swift`); 29 times (every diff's text read once per turn in the fold) |

## Adding a measure

A feature whose cost grows with something a person accumulates (rows, spaces, accounts,
windows) or that runs per redraw, per keystroke or per frame gets a measure here in the same
change: the fixture grows that thing, the script prints the number, and the limit sits between
today's value and the value of the broken version, which the pass proves by running the
scenario once against it.
