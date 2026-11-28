---
name: project-perf
description: "wheel: the cost scenarios (chat, live, spaces, hidden turns, layout, build, plugin keystroke) a diff must run after project-verify, and the limits that fail it."
---

# Performance

What Wheel may cost, measured in the real Mac app against its own wheeld and the fake agent.
A pass runs the scenario for every area its diff touches, after `project-verify`; the swarm lead runs
both after each landing. A check over its limit fails the pass. On a loaded machine (`uptime`
load average over the core count) rerun the scenario once before counting a failure, and report
both runs.

The chat and layout scripts need `python3 clients/gpui/tools/build.py`, start their own daemon and app (hidden, with
its own `HOME`), and touch nothing of the person's running Wheel; `--live` only reads the running one and works as is.
The chat (without `--live`), spaces, hidden turns and layout scripts fail against the GPUI client until wheel-9yu6.9
adds the debug routes they drive. `WHEEL_SHOTS=<dir>`
keeps each table.

| Scenario | Run | Diff that needs it |
| --- | --- | --- |
| chat | `bash .claude/skills/project-verify/tools/perf-chat.sh` (fails against the GPUI client until wheel-9yu6.9) | anything under `apple/`; a daemon change to agents, files, links or artifacts |
| live | `bash .claude/skills/project-verify/tools/perf-chat.sh --live` | every client deploy, against the installed app and running wheeld |
| spaces | `bash .claude/skills/project-verify/tools/perf-spaces.sh` (fails against the GPUI client until wheel-9yu6.9) | anything under `clients/gpui`; a change to how spaces, the sidebar or a window draw |
| hidden turns | `bash .claude/skills/project-verify/tools/perf-hidden-turns.sh` (fails against the GPUI client until wheel-9yu6.9) | anything that animates or ticks in `clients/gpui`; a change to how a hidden space is hidden |
| layout | `bash .claude/skills/project-verify/tools/grid-motion.sh` (fails against the GPUI client until wheel-9yu6.9) | anything under `clients/gpui`; a change to spaces or terminals |
| build | `bash .claude/skills/project-verify/tools/perf-build.sh` | a test that runs cargo, a change to `Cargo.toml`, `.cargo/config.toml` or a build script |
| transcript links | `python3 clients/gpui/tools/check.py` (its `chat_links` step; `target/check/links-cost.json`) | `clients/gpui/src/chat_links.rs`, `clients/gpui/src/view/links.rs`, or how the GPUI transcript caches and measures rows |
| plugin keystroke | `bash .claude/skills/project-verify/tools/perf-plugin.sh` | anything under `apple/WheelUI/Sources/WheelUI/Plugin` or `Components`, `apple/WheelLuau`, `clients/gpui/src/view/plugin*.rs`, or a wheelhouse pane script |

## chat

Six spaces, each an agent pane of 40 replies (headings, a found path, a missing path unique to
the reply, a link, code, a table) and a terminal. After launch it reads the app's CPU once a
second; then, for 36 s, the agent on screen replies every 2 s while `POST /agent/typing` types
ten characters a second into its composer. wheeld's `status` `requests` (`<client> <op>` counts
since start) gives the app's own requests.

| Measure | Limit | Now | Target |
| --- | --- | --- | --- |
| seconds until CPU under 10% after connecting | 30 | 22 | 10 (wheel-652w) |
| idle CPU, mean of 10 s | 5% | 0.1% | |
| CPU while typing and replying, mean of 20 s | 50% | 27% | 10% (wheel-3q2k) |
| app requests per reply, `mac log` left out | 3 | 1.1 | |

A client that asks again on every redraw shows in requests per reply: the reply-link code
before its fix read 78.

`--live` takes two readings from the installed app over 60 s while you use it: under 10% of one
core, and under 120 `file_peek` lines a minute in `~/Library/Logs/wheel/wheeld.log`.

## spaces

Sixteen spaces, each an agent pane of 40 replies and a terminal, the last on screen: four sidebar
toggles, then 2.5 s of window resize, every request with `quiet=1`. A hidden space stays mounted
and must cost nothing when the grid changes size.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| pane bodies, four sidebar toggles | 4 | 0 | 132 (every pane of every space on each toggle) |
| terminal resizes, four sidebar toggles | 8 | 4 | 32 |
| four sidebar toggles, duration | 5 s | 3.5 s | 6.4-8.8 s |
| pane bodies, window resize | 4 | 0 | |

A hidden space draws no chat transcript (`AgentTranscript` reads `spaceShown`), so AppKit lays out
none of its table rows while the grid moves; a transcript left scrolled back through history comes
back at the same rows. Frames: 91-98 for the toggles and 119-125 for the resize, against 62 and
98-105 with hidden transcripts mounted and 141 for the toggles with only the active space mounted.

## hidden turns

Six spaces, each an agent pane; five hidden ones hold a turn whose tool runs for 300 s, the
sixth is on screen and idle. A hidden space stays mounted, so whatever animates in it redraws
the whole window every frame unless it stops: the live line's sweep (`Shimmer`), the second
timers (`Ticking`) and the working arc all read `spaceShown`, and the arc turns as a Core
Animation animation in the render server, so the tabs' and sidebar rows' arcs for the hidden
spaces cost the main thread nothing either. A hidden transcript's table is hidden by a marker
inside its own rows (`HiddenTable`, the row's `enclosingScrollView`): the script switches with
the tabs and with the sidebar showing and requires every scroll view the app logs as hidden to
be grid-sized, never the 230 pt sidebar list or the 34 pt tab strip, which a search from a
shared ancestor found first and hid.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| idle 4 s main-thread CPU, working arcs turning | 400 ms | 57-248 ms | 1145-1199 ms (SwiftUI arcs and sweeps) |
| idle 4 s main-thread CPU, working marks off | 250 ms | 53-152 ms | 1331-1711 ms (hidden sweeps) |
| hidden scroll views that are the tab strip or sidebar list | 0 | 0 | the sidebar list and the tab strip, on a switch |

## layout

`grid-motion.sh` (fails against the GPUI client until wheel-9yu6.9 adds the debug routes it drives): a 2x2 grid of terminals through 2.5 s of divider drag, four zoom toggles and
2.5 s of window resize (`POST /windows?action=sweep`), each recorded by `POST /metrics`. Limits
are its checks: a window resize keeps at most 10 frames over 34 ms (now 2), four zoom toggles
send one `termResize` each, and a divider drag and a window resize each send none while they move
and at most 4 after (one per terminal of the grid), at any machine load. `settle` waits while a
divider is under the pointer or a window resize runs, and while a surface's pixels are not its
pane's; each wait ends 1 s after the surface's last report.

## build

`perf-build.sh` runs one `wheel-cli` integration test and `cargo build` once each to fill the
target, then the same test, `cargo build`, `cargo build -p wheelhouse` and `cargo build -p wheeld`,
counts the crates those last four compile, and counts the `libwheeld` and `libclap` rlibs the run wrote. The `cli` tests build the fake agent with an inner
`cargo build` (`fake_agent()` in `cli/tests/cli.rs`); a variable Cargo sets for the test process
reaching that build makes a build script see a changed environment, and the two builds then
recompile each other's crates on every run.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| crates the test run compiles | 0 | 0 | 15 (ring, rustls, rcgen, ureq, wheeld …: `CARGO_MANIFEST_DIR` passed on) |
| crates the build after it compiles | 0 | 0 | 7 |
| crates `cargo build -p wheelhouse` then `-p wheeld` compile after it | 0 | 0 and 0 | 42 for `-p wheelhouse` on main (`-p wheeld` alone not measured there) |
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

## plugin keystroke

`perf-plugin.sh` (needs `clients/gpui/tools/build.py dev` and `cargo build -p wheeld -p wheel-cli -p wheelhouse`) opens the
wheelhouse Beads pane over this repo's beads (583 rows, 682 components) in the hidden GPUI app against its own wheeld,
waits one idle second, types "w" to "wheel" into the search field and clears it, then presses a status box five times.
Per event it prints the Luau `update` and `view` ms, the reconcile ms, the view-tree nodes written, and, in the second
after it, the frames GPUI drew the pane in and the nodes and Table cells those frames built (the plugin op's
`perf.frames`, `perf.built` and `perf.cells`, counted per pane). GPUI builds the whole page on every frame it draws the
pane, so frames times the page's built nodes is an event's drawing work; a pane that redraws on its own shows as frames
in the idle second. It fails an event over the limits. Times follow the machine's load; the limits are counts, which do
not.

| Measure | Limit | Now | Broken |
| --- | --- | --- | --- |
| view-tree nodes written per keystroke or press | 20 | 0-11 | 96 (every component rewritten each render) |
| frames drawn in the second after an event, idle included | 8 | idle 3, keystroke 5, press 4-5 | |
| nodes built in the second after an event | 400 | idle 141, keystroke 235, press 188-235 | |

## Adding a measure

A feature whose cost grows with something a person accumulates (rows, spaces, accounts,
windows) or that runs per redraw, per keystroke or per frame gets a measure here in the same
change: the fixture grows that thing, the script prints the number, and the limit sits between
today's value and the value of the broken version, which the pass proves by running the
scenario once against it.
