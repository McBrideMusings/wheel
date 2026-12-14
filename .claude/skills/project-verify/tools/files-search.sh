#!/usr/bin/env bash
# § 2c-files search, Mac: ⌘F in a Files pane's editor opens the find box in the top right corner and
# puts the keyboard in it, so typed text is the query (the editor's text stays as it was).
# WHEEL_SHOTS=<dir> saves a snapshot.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
D="$SCR/proj"
mkdir -p "$D"
printf 'fn main() {\n    println!("hello");\n    println!("hello again");\n}\n' >"$D/main.rs"
w space new --dir "$D" >/dev/null
P="$(w space ls | jget spaces.0.root.id)"
w pane kind "$P" files --dir "$D" >/dev/null
launch_app
check "the app connects" wait_st '.connection == "connected"' 20
F=".panes[\"$P\"].files"
click() {
  local f; f="$(st "$F.frames[\"$1\"] // empty | @tsv")"
  [ -n "$f" ] || { fail "no frame for $1"; return; }
  read -r x y fw fh <<<"$f"
  app_post "/pane/click?x=$(echo "$x + $fw / 2" | bc -l)&y=$(echo "$y + $fh / 2" | bc -l)" >/dev/null
}
check "the row is drawn" wait_st "$F.frames[\"files-row:main.rs\"] != null" 20
click files-row:main.rs
check "the editor has the keyboard" wait_st "$F.open.editor_focused" 20
app_key cmd+f >/dev/null
# The hidden window draws on demand: a snapshot is the frame that places the box.
app_post "/window/snapshot?path=$SCR/first.png" >/dev/null
sleep 1
app_post "/type?text=hello" >/dev/null
sleep 1
[ -z "${WHEEL_SHOTS:-}" ] || { app_post "/window/snapshot?path=$WHEEL_SHOTS/files-search.png" >/dev/null; sleep 1; }
check "the editor text is unchanged (the query went to the box)" wait_st "$F.open.text_head | startswith(\"fn main\")" 10
finish
