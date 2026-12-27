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

# --- a page's Send, a feed's input and a folder change --------------------------------------
# A page's script sends with no act of the person, so no Send types into a waiting terminal or
# ends the wait, whoever holds the page's token.
# termof <pane>: the id of the terminal it holds.
termof() {
  w space ls | node -e '
    const walk = (o) => !o || typeof o !== "object" ? undefined
      : o.id === process.argv[1] && (o.term || o.kind?.term) ? o.term || o.kind.term
      : Object.values(o).map(walk).find(Boolean);
    console.log(walk(JSON.parse(require("fs").readFileSync(0))));
  ' "$1"
}
# cd_as <token> <pane> <dir>: ask for the pane's folder change over the socket.
cd_as() {
  node -e '
    const [url, pane, dir] = process.argv.slice(1);
    const ws = new WebSocket(url);
    ws.onopen = () => ws.send(JSON.stringify({ op: "pane_change_dir", req: 1, pane, dir, force: false }));
    ws.onmessage = (m) => { const r = JSON.parse(m.data); if (r.req === 1) { console.log(r.ev || r.op, r.message || ""); ws.close(); } };
  ' "ws://127.0.0.1:$PORT/ws?token=$1" "$2" "$3"
}
Q="$(w pane split "$P" down | tail -1)"
w pane kind "$Q" terminal >/dev/null
printf '[artifacts.send]\npath = "site"\nreply_to = "%s"\n[artifacts.plain]\npath = "site"\nreply_to = "%s"\n' "$P" "$Q" >>"$PROJ/wheel.toml"
W3="$(w pane split "$P" right | tail -1)"
w pane kind "$W3" web --artifact send >/dev/null
W4="$(w pane split "$P" right | tail -1)"
w pane kind "$W4" web --artifact plain >/dev/null
# cookie_for <pane> <token>: the page token a browser is given for it.
cookie_for() { curl -s -D - -o /dev/null "$(BASE)/artifacts/$1/index.html?token=$2" | tr -d '\r' | sed -n 's/^[Ss]et-[Cc]ookie: wheel_token=\([^;]*\).*/\1/p'; }
# page_send <pane> <page token>: the reply to a Send of SEND.
page_send() { curl -s -X POST -H "Cookie: wheel_token=$2" -d '{"summary":"SEND"}' "$(BASE)/artifacts/$1/.wheel/submit"; }

PERSONS="$(cookie_for "$W3" "$(TOKEN)")"
# A page's command holds the page pane's child token, which buys a page token of its own.
curl -s -o /dev/null -X POST -H "Cookie: wheel_token=$PERSONS" -d "{\"command\":\"true\",\"cwd\":\"$PROJ\"}" "$(BASE)/artifacts/$W3/.wheel/run"
poll 5 test -s "$INST/token.pane.$W3"
TRADED="$(cookie_for "$W3" "$(cat "$INST/token.pane.$W3")")"
check "a child trades its token for a page token" test -n "$TRADED"
w pane report needs_you --pane "$P"
c pane report working --pane "$P"
: >"$SCR/typed"
expect_out "waits on a permission prompt" "a Send with the page token a child got types nothing" page_send "$W3" "$TRADED"
expect_out "waits on a permission prompt" "nor does one with the person's page token" page_send "$W3" "$PERSONS"
sleep 0.3
eq "and nothing of the Sends arrived" "$(tr -d '\033[I' <"$SCR/typed")" ""
expect_exit_out 6 "waits on a permission prompt" "and the wait is not ended" c term send "$P" y
w term send "$P" 1 >/dev/null

# A terminal where no agent is recognised, still on the list of those that wait. The person's
# keys end a wait, so the list is written again after they start the reader.
QTERM="$(termof "$Q")"
# hold_q: put Q on the list, and restart wheeld so it reads it.
hold_q() {
  printf '%s\n' "$QTERM" >"$INST/waiting-on-person"
  c restart >/dev/null
  sleep 1
  for _ in $(seq 1 50); do c status >/dev/null 2>&1 && break; sleep 0.2; done
}
hold_q
expect_out "waits on a permission prompt" "a child's folder change types no cd" cd_as "$(cat "$CHILD")" "$Q" /
w term send "$Q" "cat >$SCR/qtyped" --enter >/dev/null
poll 5 test -e "$SCR/qtyped"
hold_q
expect_out "waits on a permission prompt" "a Send types nothing where no agent is recognised" page_send "$W4" "$(cookie_for "$W4" "$(TOKEN)")"
# A client that pictures the pane, so someone watches it and its feed takes input.
bg node -e '
  const [port, token] = process.argv.slice(1);
  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws?token=${token}`);
  ws.onopen = () => ws.send(JSON.stringify({ op: "feed_offer" }));
  ws.onmessage = async (m) => {
    const r = JSON.parse(m.data);
    if (r.ev === "feed_start") await fetch(`http://127.0.0.1:${port}/feed-picture/${r.id}`,
      { method: "PUT", headers: { Authorization: `Bearer ${token}` }, body: new Uint8Array([0xff, 0xd8, 0xff, 0xd9]) });
  };
' "$PORT" "$(TOKEN)"
sleep 1
bg curl -s -N -o "$SCR/feed.out" -H "Authorization: Bearer $(TOKEN)" "$(BASE)/feed/$Q/feed"
check "the plain terminal is watched" poll 10 test -s "$SCR/feed.out"
# feed_key <token> <key>: the status of one key sent to Q's feed.
feed_key() { http -X POST -H "Authorization: Bearer $1" -H 'Content-Type: application/json' -d "[{\"type\":\"key\",\"key\":\"$2\"}]" "$(BASE)/feed/$Q/input"; }
eq "a child's feed input is refused" "$(feed_key "$(cat "$CHILD")" z)" "403"
sleep 0.3
eq "and nothing arrived" "$(cat "$SCR/qtyped")" ""
eq "the person's feed input is taken" "$(feed_key "$(TOKEN)" a)" "204"
feed_key "$(TOKEN)" Enter >/dev/null
poll 5 grep -q a "$SCR/qtyped"
eq "and it arrives alone" "$(cat "$SCR/qtyped")" "a"
w term send "$Q" --key ctrl-c >/dev/null
w term send "$P" --key ctrl-c >/dev/null

# --- the script policy --------------------------------------------------------------------
policy() { curl -s -D - -o /dev/null -H "Authorization: Bearer $(TOKEN)" "$B/$1" | tr -d '\r' | sed -n 's/^[Cc]ontent-[Ss]ecurity-[Pp]olicy: //p'; }
check "a page allows its own script files only" grep -q "script-src 'self' 'wasm-unsafe-eval';" <<<"$(policy index.html)"
check "an SVG has the policy" grep -q script-src <<<"$(policy a.svg)"
eq "a page that opts out has none" "$(policy open.html)" ""
eq "a stylesheet has none" "$(policy a.css)" ""
finish
