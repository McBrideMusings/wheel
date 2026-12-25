#!/usr/bin/env bash
# § iPhone footer (ADR-0035): the line under an agent's composer draws its items and their presses work.
# FooterUITests, with real taps, checks Wheel's own items (a press of the branch copies it), then the
# `statusline` plugin's (the pull request from a stand-in `gh`; a press of the login runs the plugin's action).
# Shots in `$WHEEL_SHOTS`: `footer-builtin.png`, `footer-plugin.png`.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of WheelPhone. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[agent.claude]\ncommand = "%s"\nhome = "%s"\n[remote]\nlisten = "127.0.0.1:%s"\n' "$FAKE_AGENT" "$SCR/claude" "$RPORT" >"$INST/wheel.toml"
mkdir -p "$SCR/bin" "$SCR/proj/.claude" "$SCR/proj/.wheel/plugins"
printf '#!/bin/sh\necho %s\n' "'{\"number\":7,\"url\":\"https://github.com/o/r/pull/7\",\"state\":\"OPEN\"}'" >"$SCR/bin/gh"
chmod +x "$SCR/bin/gh"
export PATH="$SCR/bin:$PATH" XDG_CACHE_HOME="$SCR/cache"
# The plugin names the login only when there are two or more, and it is pressable only when the agent has a set folder.
mkdir -p "$SCR/claude"
printf '{"accounts":[{"name":".claude","dirs":["%s"]},{"name":".claude-work","dirs":["%s"]}]}\n' "$SCR/claude" "$SCR/claude-work" >"$SCR/usage.json"
git -C "$SCR/proj" init -q -b trunk && git -C "$SCR/proj" -c user.email=a@b.c -c user.name=n commit -q --allow-empty -m init
git -C "$SCR/proj" remote add origin https://github.com/o/r.git
ln -s "$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../../plugins/statusline" && pwd)" "$SCR/proj/.wheel/plugins/statusline"
start_daemon --state-file "$SCR/spaces.json" --usage-fixture "$SCR/usage.json"

S="$(w space new --dir "$SCR/proj")"
PA="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$PA" agent >/dev/null
w pane focus "$PA" >/dev/null

panes() { w pane ls | grep -c .; }
ios_ui_start FooterUITests/testItemsDrawAndPress
if step builtin; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/footer-builtin.png" >/dev/null 2>&1
  ack builtin
fi
if step copied; then
  eq "a press of the branch copies it" "$(xcrun simctl pbpaste "$UDID")" trunk
  printf '[chat.footer]\nartifact = "statusline:footer"\n' >"$SCR/proj/wheel.toml"
  BEFORE="$(panes)"
  ack copied
fi
if step plugin; then
  xcrun simctl io "$UDID" screenshot "$SHOTS/footer-plugin.png" >/dev/null 2>&1
  ack plugin
fi
if step pressed; then
  check "a press of the login runs the plugin's action" poll 20 sh -c "[ \$($(printf %q "$WHEEL") --url ws://127.0.0.1:$PORT/ws --token-file $(printf %q "$INST/token") pane ls | grep -c .) -gt $BEFORE ]"
  ack pressed
fi
ios_ui_finish footer
