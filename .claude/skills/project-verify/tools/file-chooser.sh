#!/usr/bin/env bash
# § File inputs: in the hidden Mac app, a click on `<input type="file">` in an artifact pane and in a
# browser pane reaches the app's chooser with the input's `multiple` and `accept`, and the page gets
# the files picked. A hidden app shows no panel: it answers with WHEEL_CHOOSER_PICKS.
#
#   .claude/skills/project-verify/tools/file-chooser.sh
#   # after `python3 clients/gpui/tools/build.py` and `cargo build -p wheeld -p wheel-cli`
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
chooser_cleanup() { app_cleanup; cleanup; }
trap chooser_cleanup EXIT

PORT="$(pick_port)"
printf 'first' >"$SCR/one.mp4"
printf 'second!' >"$SCR/two.png"

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/proj"
S="$(w space new --dir "$SCR/proj")"
P="$(w pane ls | awk -v s="$S" '$1 == s {print $2; exit}')"
DIR="$(w artifact new chooser --space "$S")"
cat >"$DIR/index.html" <<'HTML'
<!doctype html><meta charset="utf-8"><title>chooser</title>
<input type="file" id="many" accept="video/*,audio/*,image/*" multiple>
<input type="file" id="one">
<script src="page.js"></script>
HTML
cat >"$DIR/page.js" <<'JS'
for (const input of document.querySelectorAll("input")) {
  input.addEventListener("change", async () => {
    const read = [...input.files].map(async (f) => `${f.name}:${(await f.arrayBuffer()).byteLength}`);
    document.body.dataset[input.id] = (await Promise.all(read)).join(",");
  });
}
JS
w pane kind "$P" web --artifact chooser >/dev/null

launch_app "WHEEL_CHOOSER_PICKS=$SCR/one.mp4:$SCR/two.png"

# js <pane> <script>: the script's value in the pane's page, through the app's debug server.
js() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" --data "$(jq -cn --arg p "$1" --arg j "$2" '{pane: $p, js: $j}')" "http://127.0.0.1:$DEBUG_PORT/web/eval"; }
shows() { js "$1" "$2" | grep -qF "$3"; }
# The app's native log lines, which /state leaves out.
logs() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" --data '{"op":"status"}' "http://127.0.0.1:$DEBUG_PORT/native" | jq -r '.logs[]?'; }
logged() { logs | grep -qF "pane $1: file chooser: $2"; }

check "the artifact's page loads" poll 30 shows "$P" 'document.title' chooser
js "$P" 'document.getElementById("many").click(); 1' >/dev/null
check "a multiple input opens the chooser for several files of its types" poll 10 logged "$P" 'multiple true, folders false, types public.movie public.audio public.image'
check "the page reads the files picked" poll 10 shows "$P" 'document.body.dataset.many' 'one.mp4:5,two.png:7'
js "$P" 'document.getElementById("one").click(); 1' >/dev/null
check "a single input with no accept allows one file of any kind" poll 10 logged "$P" 'multiple false, folders false, types any'

B="$(w pane split "$P" right)"
printf '<!doctype html><title>site</title><input type="file" id="f" accept=".png,image/jpeg">\n' >"$SCR/proj/site.html"
w pane kind "$B" browser --page "file://$SCR/proj/site.html" >/dev/null
check "the browser's page loads" poll 30 shows "$B" 'document.title' site
js "$B" 'document.getElementById("f").click(); 1' >/dev/null
check "a browser pane's input opens the chooser too" poll 10 logged "$B" 'multiple false, folders false'
logs | grep -F 'file chooser:'
finish
