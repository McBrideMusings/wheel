#!/usr/bin/env bash
# § 2c-tokens: the narrower token of a process wheeld starts, a page's own token and the script
# policy on what wheeld serves (ADR-0084).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

PROJ="$SCR/proj"
mkdir -p "$PROJ/site" "$SCR/bin"
printf '<!doctype html><p>strict</p>\n' >"$PROJ/site/index.html"
printf '<!doctype html><meta name="wheel-scripts" content="any"><script>1</script>\n' >"$PROJ/site/open.html"
printf '<svg xmlns="http://www.w3.org/2000/svg"/>\n' >"$PROJ/site/a.svg"
printf 'body{}\n' >"$PROJ/site/a.css"
printf '[artifacts.site]\npath = "site"\n' >"$PROJ/wheel.toml"
# A TUI that reads raw bytes, under the name detection reads as an agent.
cat >"$SCR/bin/codex" <<'EOF'
const fs = require("fs");
process.stdin.setRawMode(true);
process.stdout.write("READY> ");
process.stdin.on("data", (d) => { if (d.includes(3)) process.exit(0); fs.appendFileSync(process.argv[2], d); });
EOF

export CODEX_HOME="$SCR/codexhome"
start_daemon
http() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

w space new --dir "$PROJ" >/dev/null
export WHEEL_SPACE="$(w space ls | jget spaces.0.id)"
P="$(w space ls | jget spaces.0.root.id)"
w pane start "$P" terminal >/dev/null
sleep 1
W2="$(w pane split "$P" right)"
w pane kind "$W2" web --artifact site >/dev/null

CHILD="$INST/token.pane.$P"
check "the terminal pane has a token file of its own" test -s "$CHILD"
eq "it is readable by its owner only" "$(stat -f %Lp "$CHILD" 2>/dev/null || stat -c %a "$CHILD")" "600"
check "and holds another token than the token file" test "$(cat "$CHILD")" != "$(TOKEN)"
# c <args>: wheel as a process of pane P runs it.
c() { "$WHEEL" --url "ws://127.0.0.1:$PORT/ws" --token-file "$CHILD" "$@"; }

check "a child reads status" c status
expect_exit_out 6 "person's to answer" "it answers no permission request" c perm answer nosuch allow
expect_exit_out 6 "person's to answer" "it sets no permission mode" c agent config nosuch mode bypassPermissions
expect_exit_out 6 "device is let in" "it enrols no tailnet" c config set server.tailnet.enabled true
expect_exit 0 "it reports its own pane" c pane report working --pane "$P"
expect_exit_out 6 "device is let in" "it opens no remote listener" c config set remote.listen 0.0.0.0:7999 --machine
expect_exit_out 6 "device is let in" "it admits no tailnet login" c config set server.tailnet.allow someone --machine
# toast <pane>: a child of pane P asks for a notification button's command to run as <pane>.
toast() {
  node -e '
    const [url, pane, out] = process.argv.slice(1);
    const ws = new WebSocket(url);
    ws.onopen = () => ws.send(JSON.stringify({ op: "toast_run", req: 1, label: "x", command: `echo ran >>${out}`, pane }));
    ws.onmessage = (m) => { const r = JSON.parse(m.data); if (r.req === 1) { console.log(r.ev || r.op, r.message || ""); ws.close(); } };
  ' "ws://127.0.0.1:$PORT/ws?token=$(cat "$CHILD")" "$1" "$SCR/toasted"
}
expect_out "may not act as $W2" "it runs no notification button as another pane" toast "$W2"
check "and the command did not run" test ! -e "$SCR/toasted"
expect_out "ok" "it runs one as its own pane" toast "$P"
expect_exit_out 6 "may not act as $W2" "it reports no other pane" c pane report working --pane "$W2"
expect_exit_out 6 "may not act as $W2" "it invokes no action as another pane" c plugin action "$W2" wheel.store.put --args '{}'
expect_exit 0 "it still opens panes" c pane split "$P" down

: >"$SCR/typed"
w term send "$P" "node $SCR/bin/codex $SCR/typed" --enter
sleep 1
# A rollout for the pane's folder, written after the fake started, is what the sampler adopts.
mkdir -p "$CODEX_HOME/sessions/2099/01/01"
printf '{"payload":{"id":"01a20000-0000-7000-8000-000000000001","cwd":"%s"}}\n' "$(cd "$PROJ" && pwd -P)" \
  >"$CODEX_HOME/sessions/2099/01/01/rollout-fake.jsonl"
for _ in $(seq 1 40); do w space ls | grep -q '"agent": *{' && break; sleep 0.25; done
check "the fake agent is adopted" grep -q '"agent": *{' <<<"$(w space ls)"
w pane report needs_you --pane "$P"
: >"$SCR/typed"
expect_exit_out 6 "waits on a permission prompt" "it types nothing into a waiting agent" c term send "$P" y
expect_exit 0 "it may report its own agent working" c pane report working --pane "$P"
expect_exit_out 6 "waits on a permission prompt" "and still types nothing" c term send "$P" y --enter
expect_exit_out 6 "waits on a permission prompt" "nor sends it a message" c agent send "$P" y
expect_exit 0 "it may restart wheeld" c restart
sleep 1
for _ in $(seq 1 50); do c status >/dev/null 2>&1 && break; sleep 0.2; done
expect_exit_out 6 "waits on a permission prompt" "after the restart it still types nothing" c term send "$P" y
w term send "$P" $'\e[I' >/dev/null
expect_exit_out 6 "waits on a permission prompt" "a focus report does not end the wait" c term send "$P" y
sleep 0.3
eq "and nothing of the child's arrived" "$(tr -d '\033[I' <"$SCR/typed")" ""
expect_exit 0 "the person's token types" w term send "$P" 1
expect_exit 0 "and the child types once the person has answered" c term send "$P" y
w term send "$P" --key ctrl-c >/dev/null

# --- the page's own token ----------------------------------------------------------------
B="$(BASE)/artifacts/$W2"
HDRS="$(curl -s -D - -o /dev/null "$B/index.html?token=$(TOKEN)")"
PAGE="$(printf %s "$HDRS" | tr -d '\r' | sed -n 's/^[Ss]et-[Cc]ookie: wheel_token=\([^;]*\).*/\1/p')"
check "the cookie is not the client token" test -n "$PAGE" -a "$PAGE" != "$(TOKEN)"
eq "the page token opens its page" "$(http -H "Cookie: wheel_token=$PAGE" "$B/")" "200"
eq "it opens no other pane" "$(http -H "Authorization: Bearer $PAGE" "$(BASE)/artifacts/$P/")" "401"
eq "it opens no file" "$(http -H "Authorization: Bearer $PAGE" "$(BASE)/file?path=/etc/hosts&any=1")" "401"
eq "it opens no socket" "$(http -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' "$(BASE)/ws?token=$PAGE")" "401"
eq "a child opens no other pane's page" "$(http -H "Authorization: Bearer $(cat "$CHILD")" "$B/")" "403"

# --- the script policy --------------------------------------------------------------------
policy() { curl -s -D - -o /dev/null -H "Authorization: Bearer $(TOKEN)" "$B/$1" | tr -d '\r' | sed -n 's/^[Cc]ontent-[Ss]ecurity-[Pp]olicy: //p'; }
check "a page allows its own script files only" grep -q "script-src 'self' 'wasm-unsafe-eval';" <<<"$(policy index.html)"
check "an SVG has the policy" grep -q script-src <<<"$(policy a.svg)"
eq "a page that opts out has none" "$(policy open.html)" ""
eq "a stylesheet has none" "$(policy a.css)" ""
finish
