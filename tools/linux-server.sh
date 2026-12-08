#!/bin/bash
# wheeld on the Linux host, the Mac's second deploy target (ADR-0058), split like the Mac's
# (ADR-0020):
#   linux-server.sh deploy    cross-compile wheeld, wheel and wheel-commands and stage them on the
#                             host as ~/.local/share/<instance>/server/versions/<source hash>-<cli>/
#                             (<cli> is 8 hex of the sha256 of `wheel`, so a CLI-only change
#                             stages a version of its own), never running them
#   linux-server.sh restart   point `current` at the staged version and run it, confirming the
#                             source hash `wheel status` reports. A running wheeld with an unchanged
#                             unit re-executes itself in place (`wheel restart`, ADR-0063): the pid
#                             stays and every terminal keeps running; agents restart. Only a
#                             missing or changed unit, or a wheeld too old to re-execute, is
#                             restarted by systemd, which ends the host's terminals. When the new
#                             wheeld does not answer as the staged version within 30 s, `current`
#                             goes back to the version that ran before and systemd starts that,
#                             and the step fails. When the running wheeld already has the staged
#                             source, only `current` moves (WHEEL_LINUX_REEXEC=1 re-executes it
#                             anyway): wheeld runs `current/wheel` by path, so the new CLI is live
#                             at once. For the `wheel` instance it also links ~/.local/bin/wheeld
#                             to `current/wheeld`
#   linux-server.sh plugins   give the host this Mac's machine plugins (~/.wheel/plugins): each is
#                             built for the host and copied in its checkout's shape to
#                             ~/.local/share/<instance>/plugins/<repo>/ (tools/linux-plugins.py),
#                             linked from the host's ~/.wheel/plugins/<id>, and a backend running
#                             there is restarted; a plugin the Mac no longer has is unlinked
# The hosts are WHEEL_LINUX_HOSTS (ssh destinations, space-separated: each step runs on every one,
# and a failure on one does not keep it from the next), read from ~/.claude/.env when not already
# set; with none, every step says so and does nothing. An unreachable host never fails the step: it
# prints the host as behind and exits 0 (a host that answers and then fails a step fails it), so the Mac's deploy and restart that call this still
# succeed. WHEEL_LINUX_INSTANCE (default wheel), WHEEL_LINUX_LISTEN (default 127.0.0.1:7420) and
# WHEEL_LINUX_ARGS (more wheeld arguments) let a check run a throwaway instance beside the real one;
# WHEEL_LINUX_REEXEC=1 makes restart re-execute a wheeld whose source is unchanged.
# Output also goes to ~/Library/Logs/wheel/deploy-linux.log.
set -euo pipefail

STEP="${1:-}"
case "$STEP" in
  deploy | restart | plugins) ;;
  *) echo "usage: linux-server.sh deploy|restart|plugins" >&2; exit 2 ;;
esac
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [ -z "${WHEEL_LINUX_HOSTS+set}" ] && [ -f "$HOME/.claude/.env" ]; then
  HOSTS="$(set -a; . "$HOME/.claude/.env"; printf '%s' "${WHEEL_LINUX_HOSTS:-}")"
else
  HOSTS="${WHEEL_LINUX_HOSTS:-}"
fi
read -r -a hosts <<<"$HOSTS"
if [ "${#hosts[@]}" -gt 1 ]; then
  status=0
  for h in "${hosts[@]}"; do WHEEL_LINUX_HOSTS="$h" bash "$0" "$STEP" || status=1; done
  exit "$status"
fi
HOST="${hosts[0]:-}"
INSTANCE="${WHEEL_LINUX_INSTANCE:-wheel}"
LISTEN="${WHEEL_LINUX_LISTEN:-127.0.0.1:7420}"
ARGS="${WHEEL_LINUX_ARGS:-}"
REEXEC="${WHEEL_LINUX_REEXEC:-}"
TARGET=x86_64-unknown-linux-gnu
SSH=(ssh -o BatchMode=yes -o ConnectTimeout=10)

LOG_DIR="$HOME/Library/Logs/wheel"
mkdir -p "$LOG_DIR"
exec > >(tee -a "$LOG_DIR/deploy-linux.log") 2>&1
say() { echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) linux $HOST: $*"; }

if [ -z "$HOST" ]; then
  echo "linux: no host set (WHEEL_LINUX_HOSTS in ~/.claude/.env); skipped"
  exit 0
fi
# Each remote step is one bash on the host, run as `bash -c <script> bash <args>` with every word
# single-quoted for whatever shell the host logs in with, so stdin stays free for data. It prints
# `key=value` lines this side reads. A host that answered ssh and then failed a step fails it.
shq() { local q=() w; for w in "$@"; do q+=("'${w//\'/\'\\\'\'}'"); done; printf '%s' "${q[*]}"; }
remote() { local script="$1"; shift; "${SSH[@]}" "$HOST" "bash -c $(shq "$script" bash "$INSTANCE" "$@")"; }
fail() { say "$*"; exit 1; }
reach="$("${SSH[@]}" "$HOST" true 2>&1)" || { say "behind: unreachable ($(printf '%s' "$reach" | tail -1))"; exit 0; }

if [ "$STEP" = deploy ]; then
  BUILD_LOG="$LOG_DIR/deploy-linux-build.log"
  say "building wheeld, wheel and wheel-commands for $TARGET; cargo's output is in $BUILD_LOG"
  if ! (cd "$ROOT" && cargo zigbuild --release --target "$TARGET.2.41" -p wheeld -p wheel-cli -p wheel-commands) >"$BUILD_LOG" 2>&1; then
    tail -5 "$BUILD_LOG"
    fail "build failed (see $BUILD_LOG); nothing was staged"
  fi
  # The files arrive as a tar on the same ssh, in a staging folder removed unless it becomes the
  # version. Its name is the copied wheeld's own source hash and a digest of `wheel`, which that
  # hash does not cover; a version that exists is never touched.
  stage="$(cat <<'EOF'
set -e
root="$HOME/.local/share/$1/server"
mkdir -p "$root/versions"
rm -rf "$root"/versions/.staging.*
staging="$(mktemp -d "$root/versions/.staging.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
tar -xf - -C "$staging"
hash="$("$staging/wheeld" --source-hash)-$(sha256sum "$staging/wheel" | cut -c1-8)"
[ -e "$root/versions/$hash" ] || mv -T "$staging" "$root/versions/$hash"
ln -sfn "versions/$hash" "$root/staged.new" && mv -T "$root/staged.new" "$root/staged"
echo "staged=$hash"
echo "current=$(basename "$(readlink "$root/current" 2>/dev/null || echo none)")"
echo "pid=$(systemctl --user show -p MainPID --value "$1.service" 2>/dev/null || echo 0)"
EOF
)"
  report="$(tar -C "$ROOT/target/$TARGET/release" -cf - wheeld wheel wheel-commands | remote "$stage")" ||
    fail "staging on the host failed; nothing new was staged"
  staged="$(sed -n 's/^staged=//p' <<<"$report")"
  current="$(sed -n 's/^current=//p' <<<"$report")"
  pid="$(sed -n 's/^pid=//p' <<<"$report")"
  if [ "$staged" = "$current" ]; then
    say "staged $staged, which is running (pid $pid)"
  else
    say "staged $staged; running ${current} (pid $pid), so the host is behind until make restart-server-linux"
  fi
  exit 0
fi

if [ "$STEP" = plugins ]; then
  STAGING="$(mktemp -d)/plugins"
  trap 'rm -rf "$(dirname "$STAGING")"' EXIT
  BUILD_LOG="$LOG_DIR/deploy-linux-plugins-build.log"
  say "building this Mac's machine plugins for $TARGET; the builds' output is in $BUILD_LOG"
  # Read from the folder by this checkout's wheeld: during a deploy that raises the compatibility
  # level the installed `wheel` refuses the server still running.
  if ! listing="$(env -u CARGO_TARGET_DIR cargo run -q --release --manifest-path "$ROOT/Cargo.toml" -p wheeld --bin wheeld -- \
    --list-plugins "$HOME/.wheel/plugins" 2>"$BUILD_LOG")"; then
    tail -5 "$BUILD_LOG"
    fail "listing this Mac's plugins failed; nothing was copied"
  fi
  if ! plan="$(printf '%s' "$listing" | python3 "$ROOT/tools/linux-plugins.py" "$STAGING" "$TARGET" "$BUILD_LOG")"; then
    tail -5 "$BUILD_LOG"
    fail "building the plugins failed; nothing was copied"
  fi
  links="$(python3 -c 'import json,sys; print(" ".join(f"{k}={v}" for k, v in json.load(sys.stdin)["links"].items()))' <<<"$plan")"
  filters=()
  while IFS= read -r p; do [ -n "$p" ] && filters+=("--filter=P $p"); done < <(python3 -c 'import json,sys; print("\n".join(json.load(sys.stdin)["protect"]))' <<<"$plan")
  "${SSH[@]}" "$HOST" "mkdir -p .local/share/$INSTANCE/plugins" || fail "could not make the plugins folder on the host"
  rsync -a --delete "${filters[@]}" -e "${SSH[*]}" "$STAGING/" "$HOST:.local/share/$INSTANCE/plugins/" ||
    fail "copying the plugins to the host failed"
  link="$(cat <<'EOF'
set -e
store="$HOME/.local/share/$1/plugins"
dir="$HOME/.wheel/plugins"
mkdir -p "$dir"
shift 2
keep=" "
for pair in "$@"; do
  id="${pair%%=*}"; keep="$keep$id "
  # A folder someone installed by hand is theirs: never replaced.
  if [ -e "$dir/$id" ] && [ ! -L "$dir/$id" ]; then echo "kept=$id"; continue; fi
  ln -sfn "$store/${pair#*=}" "$dir/$id.new" && mv -T "$dir/$id.new" "$dir/$id"
done
for l in "$dir"/*; do
  [ -L "$l" ] || continue
  case "$(readlink "$l")" in "$store"/*) ;; *) continue ;; esac
  case "$keep" in *" $(basename "$l") "*) ;; *) rm "$l"; echo "unlinked=$(basename "$l")" ;; esac
done
EOF
)"
  # shellcheck disable=SC2086
  report="$(remote "$link" "$LISTEN" $links </dev/null)" || fail "linking the plugins on the host failed"
  for u in $(sed -n 's/^unlinked=//p' <<<"$report"); do say "unlinked $u, which this Mac no longer has"; done
  for k in $(sed -n 's/^kept=//p' <<<"$report"); do say "left $k alone: the host's ~/.wheel/plugins/$k is a folder, not a link this deploy made"; done
  # A backend already running keeps its old binary until restarted; one never started starts on first use.
  cli='"$HOME/.local/share/$1/server/current/wheel" --url "ws://$2/ws" --token-file "$HOME/.local/share/$1/token"'
  listing="$(remote "$cli plugin ls --json" "$LISTEN" </dev/null)" || fail "wheel plugin ls failed on the host"
  for id in $(python3 -c 'import json,sys; print(" ".join(p["id"] for p in json.load(sys.stdin) if p.get("scope") == "machine" and (p.get("backend") or {}).get("state") in ("running", "starting")))' <<<"$listing"); do
    remote "$cli plugin restart \"\$3\"" "$LISTEN" "$id" </dev/null >/dev/null || fail "restarting the $id backend on the host failed"
    say "restarted the $id backend"
  done
  say "plugins on the host: ${links:-none}"
  exit 0
fi

UNIT="$(sed -e "s|@INSTANCE@|$INSTANCE|g" -e "s|@LISTEN@|$LISTEN|g" -e "s|@ARGS@|${ARGS:+ $ARGS}|g" "$ROOT/daemon/linux/wheeld.service.in")"
restart="$(cat <<'EOF'
set -e
root="$HOME/.local/share/$1/server"
unit="$HOME/.config/systemd/user/$1.service"
[ -L "$root/staged" ] || { echo "error=nothing staged in $root; make deploy-linux first"; exit 0; }
if [ "$(loginctl show-user "$USER" -p Linger --value 2>/dev/null)" != yes ]; then
  echo "warning=lingering is off for $USER, so wheeld stops when the last session ends (loginctl enable-linger)"
fi
mkdir -p "$(dirname "$unit")"
unit_changed=
if [ "$(cat "$unit" 2>/dev/null)" != "$3" ]; then
  unit_changed=1
  printf '%s\n' "$3" >"$unit.new" && mv -T "$unit.new" "$unit"
  systemctl --user daemon-reload
  echo "unit=installed $unit"
fi
before="$(systemctl --user show -p MainPID --value "$1.service")"
old="$(readlink "$root/current" 2>/dev/null || true)"
new="$(readlink "$root/staged")"
if [ -n "$old" ] && [ "$old" != "$new" ]; then ln -sfn "$old" "$root/previous.new" && mv -T "$root/previous.new" "$root/previous"; fi
ln -sfn "$new" "$root/current.new" && mv -T "$root/current.new" "$root/current"
# The host's own instance puts `wheeld` on the login PATH (Debian's ~/.profile adds ~/.local/bin),
# so `wheeld pair` and `wheeld tailnet up` work as typed; the link follows `current`.
if [ "$1" = wheel ]; then
  mkdir -p "$HOME/.local/bin"
  ln -sfn "$root/current/wheeld" "$HOME/.local/bin/wheeld.new" && mv -T "$HOME/.local/bin/wheeld.new" "$HOME/.local/bin/wheeld"
fi
systemctl --user enable --quiet "$1.service"
# `wheel <instance> <listen> <args>`: the CLI `current` names, aimed at this host's wheeld.
wheel() { local i="$1" l="$2"; shift 2; "$root/current/wheel" --url "ws://$l/ws" --token-file "$HOME/.local/share/$i/token" "$@"; }
# What `wheel status` says: the source hash and uptime of the wheeld that answered, or nothing.
probe() { wheel "$1" "$2" status --json 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d["host"]["source"], d["uptime_secs"])' 2>/dev/null; }
# A version is <source hash>-<cli digest>; one named by the source hash alone predates the digest.
old_source="$(basename "$old")"; old_source="${old_source%%-*}"
new_source="$(basename "$new")"; new_source="${new_source%%-*}"
# Wait until wheeld answers as $3, started after the request ($4: the uptime it had before, or "").
answered() {
  local got up
  for _ in $(seq 300); do
    read -r got up <<<"$(probe "$1" "$2")"
    if [ "$got" = "$3" ] && { [ -z "$4" ] || [ "${up:-999999}" -lt "$4" ] || [ "$4" = 0 ]; }; then return 0; fi
    sleep 0.1
  done
  echo "waited=${got:-no answer}"
  return 1
}
how=
if [ "$before" != 0 ] && [ -z "$unit_changed" ] && [ "$old_source" = "$new_source" ] && [ -z "$4" ]; then
  how=kept
elif [ "$before" != 0 ] && [ -z "$unit_changed" ]; then
  read -r _ up_before <<<"$(probe "$1" "$2")"
  # The running version's own CLI asks, since a newer one refuses a wheeld at an older compatibility
  # level. `wheel restart` answers before the exec; a wheeld too old for the op refuses it.
  case "$old" in /*) ran="$old" ;; *) ran="$root/$old" ;; esac
  if [ -n "$old" ] && "$ran/wheel" --url "ws://$2/ws" --token-file "$HOME/.local/share/$1/token" restart >/dev/null 2>&1; then
    sleep 1
    how=reexec
  fi
fi
if [ -z "$how" ]; then
  systemctl --user restart "$1.service"
  how=systemd
fi
echo "how=$how"
echo "before=$before"
echo "version=$(basename "$new")"
if [ "$how" = kept ] || answered "$1" "$2" "$new_source" "$([ "$how" = reexec ] && echo "${up_before:-0}")"; then
  echo "after=$(systemctl --user show -p MainPID --value "$1.service")"
  echo "status=$(wheel "$1" "$2" status --json 2>/dev/null | tr -d '\n')"
  exit 0
fi
echo "after=$(systemctl --user show -p MainPID --value "$1.service")"
if [ -n "$old" ] && [ "$old" != "$new" ]; then
  ln -sfn "$old" "$root/current.new" && mv -T "$root/current.new" "$root/current"
  # `staged` follows, so the next restart does not run the broken version again.
  ln -sfn "$old" "$root/staged.new" && mv -T "$root/staged.new" "$root/staged"
  systemctl --user restart "$1.service"
  if answered "$1" "$2" "$old_source" ""; then
    echo "error=the staged $(basename "$new") did not answer as $new_source within 30 s ($how); rolled back to $(basename "$old"), now pid $(systemctl --user show -p MainPID --value "$1.service"); journalctl --user -u $1.service"
    exit 0
  fi
fi
echo "error=wheel status got no answer as $new_source on $2 30 s after the restart ($how), and no earlier version answered; journalctl --user -u $1.service"
EOF
)"
report="$(remote "$restart" "$LISTEN" "$UNIT" "$REEXEC" </dev/null)" || fail "restart failed on the host"
field() { sed -n "s/^$1=//p" <<<"$report"; }
[ -z "$(field warning)" ] || say "warning: $(field warning)"
[ -z "$(field unit)" ] || say "$(field unit)"
[ -z "$(field error)" ] || fail "$(field error)"
source="$(field status | plutil -extract host.source raw -o - - 2>/dev/null || echo none)"
version="$(field version)"
case "$(field how)" in
  kept) say "moved current to $version; wheeld $source unchanged, pid $(field before) kept, so the new wheel is live and no terminal ended" ;;
  reexec) say "re-executed $INSTANCE.service in place: pid $(field before) -> $(field after), version $version, status reports source $source; terminals kept running" ;;
  *) say "restarted $INSTANCE.service: pid $(field before) -> $(field after), version $version, status reports source $source" ;;
esac
[ "$(field how)" != reexec ] || [ "$(field before)" = "$(field after)" ] || fail "the re-exec changed the pid ($(field before) -> $(field after)), so the host's terminals ended"
[ "$source" = "${version%%-*}" ] || fail "the running wheeld reports source $source, not the version current names"
