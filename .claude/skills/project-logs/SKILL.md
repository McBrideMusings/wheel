---
name: project-logs
description: "wheel: where wheeld, the Mac app and the iOS app write their logs, how they reach Loki, and the command that fetches them by device and time. Read when something happened while wheel ran \u2014 on the Mac, on the phone, at a time; fetch the lines yourself, never ask for a pasted log."
---

# Logs — wheel

wheeld keeps three files and ships them to Loki whenever the machine setting `logs.push_url`
names a push endpoint (`~/.claude/skills/ref-cells/observability/production.md`; another instance reads `logs.<instance>.push_url`, and a wheeld run with `--support-dir` but no `--machine-file` ships nothing): its own log,
the usage journal, and the lines the iOS app sends it. `wheel status` shows the shipping as `logs`:
`off`, `ok` with `last_ok_ms`, or `failing` with the error, and `waiting_bytes` either way. The
iOS app sends its own lines to the wheeld it is connected to, which ships them as
`source="app"`; a line written while disconnected waits in the app's file and goes out on
reconnect. The Mac app sends none.

**Fetch from Loki** (`LOKI_ADDR` in `~/.claude/.env`). Labels: `app="wheel"`, `source`
(`wheeld`, `journal`, `app`), `host` (the Mac wheeld runs on), `instance` (the wheeld that shipped it: `wheel` for the installed server, `wheel-dev` for the dev build), `client` (`mac`, `local`,
`device`, or for `source="app"` the app: `iphone`, `ipad`) and, for journal lines, `kind` (the request's op):

```
logcli query --since=12h '{app="wheel", source="journal"}'
logcli query --since=12h '{app="wheel", source="journal"} | json | ok="false"'
logcli query --from=2026-10-22T02:00:00Z --to=2026-10-22T09:00:00Z '{app="wheel", source="wheeld"} |= "error"'
logcli query --since=1h '{app="wheel", client="device"}'
logcli query --since=12h '{app="wheel", source="app", client="iphone"}'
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
  name), `space`, `pane`, `ok`, `ms`, `err`. Keystrokes, resizes, status and usage polls and
  render handshakes are not journaled; nothing a person typed or an agent said is.
- **Fetch:** Loki `source="journal"` (above), or the file.
- **Retention:** past 20 MB the file rolls to `usage.jsonl.1` once its lines are in Loki, or at
  40 MB regardless. The apps' lines (`applog.jsonl`) follow the same rule.
- **Shipper's position:** `<support dir>/logship/<file>.offset` holds the file's inode and the
  byte offset Loki has; a rolled file is a new inode and is read from its start.

## Mac app — this Mac

- **The GPUI client** (`clients/gpui`, installed as `Wheel.app` and `Wheel Dev.app` by
  `make deploy-client` and `deploy-dev`, ADR-0040) writes no `WheelMac.log` and ships nothing to
  Loki. Its lines are kept in memory, the last 200 each, and
  read with `WHEEL_DEBUG_PORT` set from `GET /state`'s `log` arrays (the window's, its `server`
  block's and the menu bar's); the menu bar's also go to stderr (`wheel-gpui: <line>`), which an
  app opened from Finder loses.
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
  `phone.log.1`, and `phone.log.sent` holds how far wheeld has it.
- **Fetch:** Loki `source="app", client="iphone"` (or `ipad`), once the phone has reconnected to
  its Mac since writing the line.
- **Simulator:** `xcrun simctl get_app_container booted <bundle id> data` gives the container;
  the log is under `Documents/`.
- **A real phone on this Mac's network** (Loki refused on `localhost:3100`, or the phone has not
  reconnected): pull the file out of the app's container while the phone is paired and reachable:
  `xcrun devicectl device copy from --device "$WHEEL_IOS_DEVICE" --domain-type appDataContainer --domain-identifier com.piercemakes.wheel.phone --source Documents/phone.log <dest>`.
  `WHEEL_IOS_DEVICE` is the phone's id in `~/.claude/.env` (`xcrun devicectl list devices`).
- **A phone out and about:** its lines reach Loki the next time it connects to its Mac. Until
  then, read the wheeld side of the same window: every phone request reaches wheeld and is in the
  journal as `client="device"` with the device's name.

## Devices

"The laptop", "my Mac" → this Mac's files above. "My phone" → the iOS app; its requests also
appear in wheeld.log on the Mac it is paired with.

## From a line to a fix

`wheel status` and the Mac app's debug server (`project-verify` § 4) reproduce what a line shows;
from there it is `diagnose`, an `implement` pass, and `wrap-up`.
