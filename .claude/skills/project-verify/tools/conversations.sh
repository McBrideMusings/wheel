#!/usr/bin/env bash
# § An agent pane lists conversations, the daemon's half. Two fixture stores (Claude Code's under
# CLAUDE_CONFIG_DIR, Codex's under CODEX_HOME) hold conversations for the space's directory and one
# for another directory. `wheel agent conversations` lists the directory's conversations for a Claude
# pane and a Codex pane, newest first, titled by the first real prompt, a page at a time by cursor.
# The GPUI app's list, resume and refusal are clients/gpui/src/bin/check.rs `conversations`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
trap 'rm -rf "$FH"; cleanup' EXIT

FH="$(mktemp -d "${TMPDIR:-/tmp}/wheel-conv-XXXX")"
mkdir -p "$SCR/proj" "$SCR/other"
DIR="$(cd "$SCR/proj" && pwd -P)"
OTHER="$(cd "$SCR/other" && pwd -P)"
mangle() { printf '%s' "$1" | sed 's/[^A-Za-z0-9]/-/g'; }

export CLAUDE_CONFIG_DIR="$FH/claude" CODEX_HOME="$FH/codex"
CP="$CLAUDE_CONFIG_DIR/projects/$(mangle "$DIR")"
mkdir -p "$CP" "$CODEX_HOME/sessions/2026/11/10"
claude_line() { printf '{"type":"user","uuid":"u-%s","timestamp":"2026-11-10T10:00:00.000Z","sessionId":"%s","cwd":"%s","message":{"role":"user","content":"%s"}}\n' "$1" "$1" "$DIR" "$2"; }
C1=11111111-1111-4111-8111-111111111111
C2=22222222-2222-4222-8222-222222222222
C3=33333333-3333-4333-8333-333333333333
claude_line "$C1" "fix the flaky restore test" >"$CP/$C1.jsonl"; touch -t 202611010900 "$CP/$C1.jsonl"
claude_line "$C2" "add resume to the agent pane" >"$CP/$C2.jsonl"
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"- **Bold** and `code`.\\n\\nA later paragraph."}]}}\n' >>"$CP/$C2.jsonl"
touch -t 202611080900 "$CP/$C2.jsonl"
claude_line "$C3" "why does deploy-client hang" >"$CP/$C3.jsonl"
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"  It hangs\\n  on the second rename.  "}]}}\n' >>"$CP/$C3.jsonl"
touch -t 202611092000 "$CP/$C3.jsonl"
codex_file() { # id cwd prompt mtime
  printf '{"type":"session_meta","payload":{"id":"%s","cwd":"%s"}}\n{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions\\nx"}]}}\n{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"%s"}]}}\n' "$1" "$2" "$3" >"$CODEX_HOME/sessions/2026/11/10/rollout-$1.jsonl"
  touch -t "$4" "$CODEX_HOME/sessions/2026/11/10/rollout-$1.jsonl"
}
codex_file cx-1 "$DIR" "port the gallery modifiers" 202611061200
codex_file cx-2 "$DIR" "profile the transcript redraw" 202611091200
codex_file cx-3 "$OTHER" "someone else's project" 202611091300

printf '[agent.claude]\ncommand = "%s"\n[agent.codex]\ncommand = "%s"\n' "$FAKE_AGENT" "$FAKE_AGENT" >"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

S="$(w space new --dir "$DIR")"
sp() { w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | objects | select(.node? == "pane") | .id] | .[]'; }
while [ "$(sp | wc -l)" -lt 3 ]; do w pane split "$(sp | tail -1)" down >/dev/null; done
read -r P1 P2 P3 < <(sp | tr '\n' ' ')
w pane start "$P1" agent >/dev/null
w pane start "$P2" agent --agent codex >/dev/null
w pane start "$P3" agent >/dev/null

# 1. The CLI lists them through the same op the app uses.
listing() { w agent conversations "$1" --json 2>/dev/null | jq -r '[.[] | "\(.id)|\(.title)"] | join(",")'; }
eq "claude lists the directory's three, newest first" "$(listing "$P1")" "$C3|why does deploy-client hang,$C2|add resume to the agent pane,$C1|fix the flaky restore test"
eq "claude carries the last reply: the first paragraph, whitespace collapsed, only where there is one" "$(w agent conversations "$P1" --json 2>/dev/null | jq -r '[.[] | .last_reply // "-"] | join(",")')" "It hangs on the second rename.,- **Bold** and \`code\`.,-"
eq "a page of two is the two newest" "$(w agent conversations "$P1" --json --limit 2 2>/dev/null | jq -r '[.[].id] | join(",")')" "$C3,$C2"
CURSOR="$(w agent conversations "$P1" --json --limit 2 2>/dev/null | jq -r '.[-1].updated_at')"
eq "the page after it, by cursor, is the oldest" "$(w agent conversations "$P1" --json --before "$CURSOR" 2>/dev/null | jq -r '[.[].id] | join(",")')" "$C1"
eq "codex lists the directory's two (not the other directory's), titled past the instructions block" "$(listing "$P2")" "cx-2|profile the transcript redraw,cx-1|port the gallery modifiers"

finish
