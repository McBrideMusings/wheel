---
name: project-logs
description: "wheel: where wheeld, the Mac app and the iOS app write their logs, how they reach Loki, and the command that fetches them by device and time. Read when something happened while wheel ran \u2014 on the Mac, on the phone, at a time; fetch the lines yourself, never ask for a pasted log."
---

# Logs — wheel

wheeld keeps two files and ships them to Loki whenever the machine setting `logs.push_url`
names a push endpoint (`~/.claude/skills/ref-cells/observability/production.md`; another instance reads `logs.<instance>.push_url`, and a wheeld run with `--support-dir` but no `--machine-file` ships nothing): its own log
and the usage journal. `wheel status` shows the shipping as `logs`: `off`, `ok` with `last_ok_ms`,
or `failing` with the error, and `waiting_bytes` either way. The Mac app and the iPhone app ship
their own lines to Loki themselves, through the `logship` library, with no wheeld in between, so a
window or phone attached to no wheeld, or to one that is down, still leaves a record. A build ships
only when `WHEEL_LOGSHIP_ENDPOINT` (in `~/.claude/.env`) was set when it was made; the deploys
write it into the Mac bundle's `Info.plist` and the phone's, and an unset one ships nothing.

**Fetch from Loki** (`LOKI_ADDR` in `~/.claude/.env`). wheeld's labels: `app="wheel"`, `source`
(`wheeld`, `journal`), `host` (the Mac wheeld runs on), `instance` (the wheeld that shipped it: `wheel` for the installed server, `wheel-dev` for the dev build), `client` (`mac`, `local`,
`device`) and, for journal lines, `kind` (the request's op). The apps' labels, from `logship`:
`app` (`wheel-mac`, `wheel-mac-dev`, `wheel-phone`; a check's scratch run uses `wheel-e2e`),
`device` (the Mac's host name; `iphone` or `ipad`), `platform`, `env`, `build` and `level`. An app
line reads `[area] message` with the area `net`, `chat`, `ui` or `app`.

```
logcli query --since=12h '{app="wheel", source="journal"}'
logcli query --since=12h '{app="wheel", source="journal"} | json | ok="false"'
logcli query --from=2026-10-22T02:00:00Z --to=2026-10-22T09:00:00Z '{app="wheel", source="wheeld"} |= "error"'
logcli query --since=1h '{app="wheel", client="device"}'
logcli query --since=12h '{app="wheel-mac"} |= "[net]"'
logcli query --since=12h '{app="wheel-mac"} |= "empty prompt drawn"'
logcli query --since=12h '{app="wheel-phone", device="iphone"}'
```

Every line starts with an ISO 8601 timestamp. Read the user's "last night" or "just now" as a
window, say the window used in UTC beside their local time, and filter on the prefix, e.g.
`grep '^2026-10-22T0[2-9]'`. wheeld's lines are UTC (`Z`).

## wheeld — this Mac

- **File:** `~/Library/Logs/<instance>/wheeld.log`; the instance is `wheel` for the installed
  server, `wheel-dev` for a dev build, and `--log-dir` overrides the directory. `wheel status`
  prints the running daemon's `log_path`.
- **Launch agent:** the installed server runs as `com.piercemakes.wheel.daemon`
  (`com.piercemakes.wheel.dev.daemon` for Debug) with no `--log-dir`;
  `launchctl print gui/$(id -u)/com.piercemakes.wheel.daemon` shows its arguments and state.
- **What:** `tracing` lines, level from `WHEEL_LOG` (default `info`): every client connection,
  request and refusal, pane and agent lifecycle, refresh commands.
- **Fetch:** Loki (above), or `grep '^2026-10-22T14' ~/Library/Logs/wheel/wheeld.log`.
- **Retention:** past 20 MB the file rolls to `wheeld.log.1` once Loki has every line of it, or
  at 40 MB regardless; Loki keeps 90 days. The shipper's own lines (`wheeld::logship`) stay in
  the file and never ship.

## Usage journal — this Mac

- **File:** `<support dir>/usage.jsonl` (`~/Library/Application Support/wheel/usage.jsonl`), one
  JSON line per request a client made: `ts_ms`, `op`, `client`, `device` (a paired device's
  name), `space`, `pane`, `ok`, `ms`, `err`. A request of an op in `QUIET_OPS`
  (`proto/src/ops.rs`: keystrokes, resizes, polls, subscriptions, file watches, reports) is
  journaled only when it fails; nothing a person typed or an agent said is.
- **Fetch:** Loki `source="journal"` (above), or the file.
- **Retention:** past 20 MB the file rolls to `usage.jsonl.1` once its lines are in Loki, or at
  40 MB regardless.
- **Shipper's position:** `<support dir>/logship/<file>.offset` holds the file's inode and the
  byte offset Loki has; a rolled file is a new inode and is read from its start.

## Mac app — this Mac

- **The GPUI client** (`clients/gpui`, installed as `Wheel.app` and `Wheel Dev.app` by
  `make deploy-client` and `deploy-dev`, ADR-0040) ships to Loki as `app="wheel-mac"`
  (`wheel-mac-dev`): every connect, handshake and level, refusal for a level mismatch, close with
  its reason, reconnect with its back-off (per wheeld, and while attached to none), every request
  as `request server=<s> op=<op> pane=<id> ok=<bool> ms=<n>` (never typed text, prompts or
  tokens) except one of an op in `QUIET_OPS` that worked, which leaves no line (wheeld sends that
  list in `status` as `quiet_ops`, so an app that never reached a wheeld logs every request), transcript lines (`replaced by an attach, N events in`, `empty prompt drawn, state=…
  context=…`, which says why a blank agent pane is blank), pane builds and panics (the place,
  never the message). A URL becomes `<url>` and a double-quoted span `"…"`; lines that name a
  space, a host, a path or typed text stay in memory.
- **Frame times:** a frame over 20 ms leaves `slow frame: <ms> ms (render …, layout and paint <ms>)
  in space <s>: <pane> <plugin/pane or kind> <ms> (<component> <ms>, …, layout and other <ms>), …`
  (the three costliest panes, at most one line a second), and each minute in which the window drew
  leaves `frames: <n> in <s> s, typical <ms>, 95th <ms>, worst <ms>, <n> over 20 ms; slowest pane …`.
  A pane's number holds the layout of its cached body; the window's own layout is in no pane.
- **File:** its spool is `~/Library/Logs/<wheel|wheel-dev>/mac-app/spool.jsonl`, where lines wait
  while Loki is unreachable. The last 200 lines of each log are also in memory, read with
  `WHEEL_DEBUG_PORT` set from `GET /state`'s `log` arrays (the window's, its `server` block's and
  the menu bar's); the menu bar's also go to stderr (`wheel-gpui: <line>`), which an app opened
  from Finder loses.
- **File:** `~/Library/Logs/wheel/sidebar-edge.log`, one line per press and release of the sidebar's
  resize edge: Unix seconds, then the width in points.

## Deploys and server restarts — this Mac

- **Files:** `~/Library/Logs/wheel/deploy-release.log` (`make deploy-client`) and
  `deploy-dev.log` (`make deploy-dev`), one UTC-stamped line per step: staged, stopping (with
  pids), installed, launched; the client's build (`clients/gpui/tools/build.py`) output goes to
  `deploy-<variant>-build.log`, replaced each run. `~/Library/Logs/wheel/restart-server.log` holds each `make restart-server`
  and `restart-server-dev`: the service, the pid before and after, and the executable the new
  one runs.
- **Fetch:** `grep '^2026-10-30T14' ~/Library/Logs/wheel/deploy-release.log`; the deploy and
  restart logs grow without a roll and are not shipped to Loki.

## iOS app — the phone

- **File:** `Documents/phone.log` inside the app's container; past 10 MB it rolls to
  `phone.log.1`. It holds every line; only connection, request and level lines also ship, and a
  request that worked of an op in `QUIET_OPS` (above) stays in the file.
- **Fetch:** Loki `app="wheel-phone", device="iphone"` (or `ipad`), as soon as the phone has a
  network path to Loki, wheeld or not.
- **Simulator:** `xcrun simctl get_app_container booted <bundle id> data` gives the container;
  the log is under `Documents/`.
- **A real phone on this Mac's network** (Loki refused on `localhost:3100`, or the phone has not
  reconnected): pull the file out of the app's container while the phone is paired and reachable:
  `xcrun devicectl device copy from --device "$WHEEL_IOS_DEVICE" --domain-type appDataContainer --domain-identifier com.piercemakes.wheel.phone --source Documents/phone.log <dest>`.
  `WHEEL_IOS_DEVICE` is the phone's id in `~/.claude/.env` (`xcrun devicectl list devices`).
- **A phone out and about:** it ships its own lines (above); its requests also reach wheeld and
  are in the journal as `client="device"` with the device's name.

## Devices

"The laptop", "my Mac" → this Mac's files above. "My phone" → the iOS app; its requests also
appear in wheeld.log on the Mac it is paired with.

## From a line to a fix

`wheel status` and the Mac app's debug server (`project-verify` § 4) reproduce what a line shows;
from there it is `diagnose`, an `implement` pass, and `wrap-up`.
