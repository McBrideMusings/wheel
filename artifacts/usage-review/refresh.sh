#!/bin/sh
# Writes $WHEEL_DATA_DIR/review.json, what review.js turns into the page's nights: {"pages": [the
# Companion relay's GET /api/companion/messages replies, newest first], "flags": [the review.flag
# lines of wheeld's usage journal, as text]}. Needs RELAY_URL and RELAY_API_KEY in the environment
# wheeld runs in, plus curl; reads and writes JSON with /usr/bin/plutil, which every Mac carries.
# A failure is written to review.json as {"error": "..."} so the page shows it.
out="${WHEEL_DATA_DIR:?WHEEL_DATA_DIR is not set}/review.json"
journal="$WHEEL_DATA_DIR/../../usage.jsonl"
put() { plutil -insert "$@" "$out.tmp"; } # put <keypath> <-type> [value]
fail() { printf '{"pages":[]}' >"$out.tmp" && put error -string "$1" && mv "$out.tmp" "$out"; exit 0; }

[ -n "$RELAY_URL" ] && [ -n "$RELAY_API_KEY" ] || fail "RELAY_URL and RELAY_API_KEY are not set in wheeld's environment"
pages=""
before=""
for _ in 1 2 3 4 5; do # the relay answers at most 100 messages a page
  page="$(curl -fsS -m 15 -H "Authorization: Bearer $RELAY_API_KEY" "$RELAY_URL/api/companion/messages?limit=100${before:+&before=$before}")" \
    || fail "GET $RELAY_URL/api/companion/messages failed"
  printf %s "$page" | plutil -convert json -o /dev/null - 2>/dev/null || fail "could not read the relay's reply"
  pages="$pages${pages:+,}$page"
  [ "$(printf %s "$page" | plutil -extract has_more raw -o - - 2>/dev/null)" = true ] || break
  before="$(printf %s "$page" | plutil -extract next_before raw -o - - 2>/dev/null)"
  [ -n "$before" ] || break
done

printf '{"pages":[%s]}' "$pages" >"$out.tmp"
put flags -array
i=0
if [ -r "$journal" ]; then
  grep -F '"op":"review.flag"' "$journal" | while IFS= read -r line; do
    put "flags.$i" -string "$line"
    i=$((i + 1))
  done
fi
mv "$out.tmp" "$out"
