#!/usr/bin/env bash
# § 2c-files, Mac (wheel-vta02.7): closing a Files pane that holds unsaved edits asks
# first, in the close question, with Save, Don't Save and Cancel; a clean one closes at once. Driven
# in the hidden app: ⌘W, Esc and Return are real keys, the tab close goes through the debug route
# that calls what the tab's × calls, and Save is pressed through
# `/confirm?answer=save`, which calls what the button calls.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'chmod 755 "$SCR/proj/ro" 2>/dev/null; app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
D="$SCR/proj"
mkdir -p "$D/ro"
printf 'd original\n' >"$D/ro/d.txt"
for f in a b c e; do printf '%s original\n' "$f" >"$D/$f.txt"; done
w space new --dir "$D" >/dev/null
S="$(w space ls | jget spaces.0.id)"
P="$(w space ls | jget spaces.0.root.id)"
expect_exit 0 "the first pane shows a.txt" w pane kind "$P" files --file "$D/a.txt"

launch_app
check "the app connects" wait_st '.connection == "connected"' 20
key() { app_key "$1" >/dev/null; }
C=".confirmation"

# dirty <pane> <file> <text>: the pane opens <file>, gets the keyboard, and <text> is typed into it.
dirty() {
  local F=".panes[\"$1\"].files"
  check "$1 opens $2" wait_st "$F.open.path == \"$2\" and $F.open.shows == \"text\"" 20
  app_post "/pane/focused?pane=$1" >/dev/null
  check "$1's editor has the keyboard" wait_st "$F.open.editor_focused" 10
  app_post "/type?text=$3" >/dev/null
  check "$1 holds unsaved edits" wait_st "$F.open.dirty" 10
}
new_pane() {
  local n; n="$(w pane split "$P" right)"
  w pane kind "$n" files --file "$D/$1" >/dev/null
  echo "$n"
}

# 1-2. ⌘W asks, naming the file; Esc keeps the pane and its edits.
dirty "$P" a.txt "mine%20"
key cmd+w
check "⌘W asks first, naming the unsaved file" wait_st "$C.rows == [{\"pane\":\"$P\",\"line\":\"a.txt has unsaved edits\"}] and $C.button == \"Don't Save\" and $C.save == [\"$P\"]" 10
echo "     question: $(st -c "$C | {title, button, rows, save}")"
key escape
check "Esc drops the question" wait_st "$C == null" 10
check "the pane and its edits stay" wait_st ".panes[\"$P\"].files.open.dirty" 5
eq "nothing reached the disk" "$(cat "$D/a.txt")" "a original"

# 3. Save writes the edits, then closes the pane.
N="$(new_pane b.txt)"
dirty "$N" b.txt "saved%20"
app_post "/pane/close?pane=$N" >/dev/null
check "the close asks" wait_st "$C.save == [\"$N\"]" 10
app_post "/confirm?answer=save" >/dev/null
check "Save closes the pane once saved" wait_st ".panes[\"$N\"] == null" 10
eq "the edit is on disk" "$(cat "$D/b.txt")" "saved b original"
check "the log names the save before the close" wait_st "[.log[] | select(test(\"saved, so ClosePane\"))] | length > 0" 10

# 4. Don't Save (Return) closes the pane and drops the edits.
N="$(new_pane c.txt)"
dirty "$N" c.txt "dropped%20"
key cmd+w
check "⌘W asks" wait_st "$C.save == [\"$N\"]" 10
key enter
check "Don't Save closes the pane" wait_st ".panes[\"$N\"] == null" 10
eq "the dropped edit never reached the disk" "$(cat "$D/c.txt")" "c original"

# 5. A save that fails keeps the pane: the step is dropped and the note says why. A save writes
# beside the file and renames, so the folder, not the file, is made read-only.
N="$(new_pane ro/d.txt)"
dirty "$N" d.txt "refused%20"
chmod 555 "$D/ro"
key cmd+w
check "⌘W asks" wait_st "$C.save == [\"$N\"]" 10
app_post "/confirm?answer=save" >/dev/null
check "a failed save keeps the pane, its edits and a note" wait_st ".panes[\"$N\"].files.open.dirty and ((.panes[\"$N\"].files.open.note // \"\") | startswith(\"Not saved\"))" 10
check "the log says the close was dropped" wait_st "[.log[] | select(test(\"not saved, so ClosePane\"))] | length > 0" 10
check "the pane is still there" wait_st ".panes[\"$N\"] != null" 5
chmod 755 "$D/ro"

key cmd+w
check "the next ⌘W asks again" wait_st "$C.save == [\"$N\"]" 10
key enter
check "Don't Save closes it" wait_st ".panes[\"$N\"] == null" 10

# 6. Closing the tab asks about its Files pane; Cancel keeps the tab.
app_post "/space/close?id=$S" >/dev/null
check "closing the tab asks, naming a.txt" wait_st "($C.rows | map(.line) | index(\"a.txt has unsaved edits\")) != null and $C.save == [\"$P\"]" 10
key escape
check "Cancel keeps the tab" wait_st "$C == null" 10
w space ls | grep -q "$S" || fail "the tab closed on Cancel"

# 7. A clean Files pane closes at once.
N="$(new_pane e.txt)"
check "e.txt opens" wait_st ".panes[\"$N\"].files.open.path == \"e.txt\"" 20
app_post "/pane/close?pane=$N" >/dev/null
check "a clean Files pane closes with no question" wait_st ".panes[\"$N\"] == null" 10
eq "no question was asked" "$(st "$C")" null

# 8. A Files pane can be split or replaced (wheel-vta02.20): its menu offers the splits and Change Type, and
# replacing a pane that holds unsaved edits asks first.
N="$(new_pane e.txt)"
check "e.txt opens again" wait_st ".panes[\"$N\"].files.open.path == \"e.txt\"" 20
M=".panes[\"$N\"].menu"
check "the Files pane's menu offers Split Right" wait_st "[$M[] | (., .children[]) | select(.id == \"split-right\" and .enabled)] | length == 1" 10
check "the Files pane's menu offers Change Type ▸ Browser" wait_st "[$M[] | (., .children[]) | select(.id == \"kind:browser\" and .enabled)] | length == 1" 10
dirty "$N" e.txt "replaced%20"
app_post "/panemenu?action=run&pane=$N&item=kind:browser" >/dev/null
check "Change Type on a pane with unsaved edits asks first" wait_st "$C.save == [\"$N\"]" 10
key escape
check "Cancel keeps the Files pane" wait_st "$C == null and .panes[\"$N\"].kind == \"files\"" 10
app_post "/pane/focused?pane=$N" >/dev/null
app_post "/action?id=pane-terminal" >/dev/null
check "Show a Terminal in This Pane on it asks first" wait_st "$C.save == [\"$N\"]" 10
key enter
check "Don't Save replaces it with a terminal" wait_st ".panes[\"$N\"].kind == \"terminal\"" 10
eq "the replaced edit never reached the disk" "$(cat "$D/e.txt")" "e original"

check "the app is still up" app_get /state
finish
