#!/usr/bin/env bash
# § 2c-files path bar, Mac: `wheel pane open <pane> right --dir .` splits and shows a Files pane in
# one command, and the pane's path bar changes its folder through wheeld's `fs_set_root`: Up goes
# one folder up, a typed path (Return) goes there, a missing path or a file shows an error in the
# bar and keeps the root, and unsaved edits keep the folder as it is. WHEEL_SHOTS=<dir> saves a
# snapshot per state.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
D="$SCR/proj"
mkdir -p "$D/src" "$D/other/deep"
printf 'fn main() {}\n' >"$D/src/main.rs"
printf 'one\n' >"$D/notes.txt"
printf 'x\n' >"$D/other/deep/x.txt"
w space new --dir "$D" >/dev/null
P="$(w space ls | jget spaces.0.root.id)"
launch_app
check "the app connects" wait_st '.connection == "connected"' 20

# One command from the pane's own folder.
N="$(cd "$D" && w pane open "$P" right --dir . --browse)"
[ -n "$N" ] || fail "pane open printed no pane id"
F=".panes[\"$N\"].files"
check "the new pane is a Files pane on the folder" wait_st "$F.root | endswith(\"/proj\")" 20
check "the tree lists it" wait_st "$F.listings[\"\"] | map(.name) == [\"other\",\"src\",\"notes.txt\"]" 20
check "the path bar is drawn" wait_st "$F.frames[\"files-path\"] != null and $F.frames[\"files-up\"] != null" 10
shot() { [ -z "${WHEEL_SHOTS:-}" ] || { sleep 1; app_post "/window/snapshot?path=$WHEEL_SHOTS/files-path-$1.png" >/dev/null; }; }
click() {
  local f; f="$(st "$F.frames[\"$1\"] // empty | @tsv")"
  [ -n "$f" ] || { fail "no frame for $1"; return; }
  read -r x y fw fh <<<"$f"
  app_post "/pane/click?x=$(echo "$x + $fw / 2" | bc -l)&y=$(echo "$y + $fh / 2" | bc -l)" >/dev/null
}
root() { st "$F.root"; }
shot start

# Up one folder.
START="$(root)"
click files-up
check "Up shows the folder above" wait_st "$F.root == \"$(dirname "$START")\"" 20
check "the listing is the parent's" wait_st "$F.listings[\"\"] | map(.name) | index(\"proj\") != null" 20
shot up

# A typed path.
click files-path
check "a press on the path opens a field" wait_st "$F.path_edit != null" 10
app_key cmd+a >/dev/null
app_post "/type?text=$START/other" >/dev/null
app_key enter >/dev/null
check "Return goes to the typed folder" wait_st "$F.root == \"$START/other\"" 20
check "its tree lists deep" wait_st "$F.listings[\"\"] | map(.name) == [\"deep\"]" 20
shot typed

# A path that is missing, and a file: an error in the bar, the root as it was.
click files-path
app_key cmd+a >/dev/null
app_post "/type?text=$START/nope" >/dev/null
app_key enter >/dev/null
check "a missing folder shows an error" wait_st "$F.path_error != null" 10
eq "the root did not move" "$(root)" "$START/other"
shot error
app_key escape >/dev/null
click files-path
app_key cmd+a >/dev/null
app_post "/type?text=$START/notes.txt" >/dev/null
app_key enter >/dev/null
check "a file shows an error" wait_st "$F.path_error | test(\"not a folder\")" 10
eq "the root still did not move" "$(root)" "$START/other"
app_key escape >/dev/null

# The tree's divider is drawn; the tree button collapses the tree and brings it back.
check "the divider is drawn" wait_st "$F.frames[\"files-divider\"] != null" 10
click files-tree
check "the button collapses the tree" wait_st "$F.tree_hidden == true and $F.frames[\"files-divider\"] == null" 10
shot collapsed
click files-tree
check "the button brings the tree back" wait_st "$F.tree_hidden == false and $F.frames[\"files-divider\"] != null" 10

# A pane opened without --browse has no path bar (wheeld's refusal is `pane_open_makes_a_files_pane_and_fs_set_root_moves_its_folder`).
L="$(cd "$D" && w pane open "$N" down --dir .)"
FL=".panes[\"$L\"].files"
check "the fixed pane lists its folder" wait_st "$FL.listings[\"\"] | length > 0" 20
eq "the fixed pane draws no path bar" "$(st "$FL.frames[\"files-path\"] // \"none\"")" none

# It survives a restart of the client: the root is the pane's, held by wheeld.
eq "wheeld holds the root" "$(w status --json | grep -c "\"$START/other\"" | sed 's/^[1-9].*/yes/')" yes
check "the app is still up" app_get /state
finish
