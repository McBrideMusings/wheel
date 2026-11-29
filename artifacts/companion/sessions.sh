#!/bin/bash
# Writes $WHEEL_DATA_DIR/sessions.json, what sessions.js turns into the page's rows: {"at": <unix s>,
# "source", "transcripts": [{"id", "project"}] newest first, "status" and "perms" (the raw replies of
# `wheel status --json` and `wheel perm list`), "error", "wheel_error"}. Reads and writes JSON with
# /usr/bin/plutil, so it needs nothing the Mac does not carry; the "wheel" source and a
# "session:<pane or session name>" source also need the wheel CLI (WHEEL_BIN, else wheel on PATH).
# A failure is written as "error" (or "wheel_error" for the wheel CLI) so the page shows it.
#
# config.json "source":
#   all             every *.jsonl under "roots" written in the last 20 s; its project is the cwd field
#   wheel           agent panes with a turn running, or waiting on a permission request
#   session:<id>    one transcript (by session id) or one agent pane (by pane id or session name)
here="$(cd "$(dirname "$0")" && pwd)"
out="${WHEEL_DATA_DIR:?WHEEL_DATA_DIR is not set}/sessions.json"
cfg="${COMPANION_CONFIG:-$here/config.json}"
wheel="${WHEEL_BIN:-wheel}"
window=20
errors=""
note() { errors="${errors:+$errors; }$1"; }
get() { plutil -extract "$1" raw -o - "$2" 2>/dev/null; } # get <keypath> <file or ->: one value, or exit 1

printf '{"at":%s}' "$(date +%s)" >"$out.tmp"
put() { plutil -insert "$@" "$out.tmp"; } # put <keypath> <-type> [value]

if [ -r "$cfg" ] && plutil -convert json -o /dev/null "$cfg" 2>/dev/null; then
  source="$(get source "$cfg")" || source=all
  roots=""
  if plutil -extract roots json -o /dev/null "$cfg" 2>/dev/null; then
    i=0
    while root="$(get "roots.$i" "$cfg")"; do roots="$roots$root"$'\n'; i=$((i + 1)); done
  else
    roots='$HOME/.claude/projects'
  fi
else
  source=all; roots='$HOME/.claude/projects'; note "config.json is unreadable"
fi

transcripts() { # transcripts <only session id or empty>: rows for transcripts written in the window, newest first
  local ref only="$1" root file id project line found="" n=0
  put transcripts -array
  ref="$(mktemp)"
  touch -t "$(date -v-"${window}"S +%Y%m%d%H%M.%S)" "$ref"
  while IFS= read -r root; do
    [ -n "$root" ] || continue
    root="${root/#\$HOME/$HOME}"; root="${root/#\~/$HOME}"
    [ -d "$root" ] || continue
    # A session's subagents write <session>/subagents/agent-*.jsonl; they are not sessions of their own.
    found="$found$(find "$root" -name '*.jsonl' -not -path '*/subagents/*' -newer "$ref" -exec stat -f '%m %N' {} + 2>/dev/null)
"
  done <<<"$roots"
  rm -f "$ref"
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    id="$(basename "$file" .jsonl)"
    [ -z "$only" ] || [ "$id" = "$only" ] || continue
    project=""
    while IFS= read -r line; do
      project="$(printf %s "$line" | get cwd -)" && [ -n "$project" ] && break
      project=""
    done < <(head -n 50 "$file")
    [ -n "$project" ] || continue
    put "transcripts.$n" -dictionary && put "transcripts.$n.id" -string "$id" && put "transcripts.$n.project" -string "$project"
    n=$((n + 1))
  done < <(printf %s "$found" | sort -rn | cut -d' ' -f2-)
}

panes() { # the raw status and permission list sessions.js reads agent panes from
  local status perms
  if status="$("$wheel" status --json 2>&1)" && perms="$("$wheel" perm list 2>&1)" \
    && put status -json "$status" 2>/dev/null && put perms -json "$perms" 2>/dev/null; then
    return 0
  fi
  put wheel_error -string "wheel status or perm list failed"
}

case "$source" in
  all) transcripts "" ;;
  wheel) panes ;;
  session:*) put only -string "${source#session:}"; panes; transcripts "${source#session:}" ;;
  *) note "source $source is not all, wheel or session:<id>" ;;
esac

put source -string "$source"
[ -z "$errors" ] || put error -string "$errors"
mv "$out.tmp" "$out"
