#!/bin/bash
# wheeld on the Linux host, the Mac's second deploy target (ADR-0058), split like the Mac's
# (ADR-0020):
#   linux-server.sh deploy    build wheeld, wheel and wheel-commands on WHEEL_BUILD_HOST and stage them on the
#                             host as ~/.local/share/<instance>/server/versions/<source hash>-<cli>/
#                             (<cli> is 8 hex of the sha256 of `wheel` and `wheel-restart`, so a
#                             change to either stages a version of its own), never running them
#   linux-server.sh restart   run the staged version's daemon/linux/wheel-restart, the step wheeld
#                             runs for `server_update` too: point `current` at the staged version
#                             and run it, confirming the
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
#                             and ~/.local/bin/wheel to `current`, so a Mac's ssh route finds `wheel`
#   linux-server.sh pages     copy this Mac's page files (~/.wheel/page-files, what pages load from
#                             `.wheel/`) to the host's, over what is there
#   linux-server.sh plugins   give the host this checkout's own plugins (kennel, statusline, swarmchat in plugins/):
#                             copied to ~/.local/share/<instance>/plugins/wheel/, linked from the host's
#                             ~/.wheel/plugins/<id>; swarmchat's install.py puts its command and hooks on the
#                             host, and a backend running there is restarted
# The Linux programs are compiled on WHEEL_BUILD_HOST (an ssh destination of a Linux machine with
# cargo-zigbuild), never on this Mac: `deploy` pushes this checkout's HEAD to a repo of its own there
# (~/.cache/wheel-linux-build), builds it, and stages the result on the host.
# The hosts are WHEEL_LINUX_HOSTS (ssh destinations, space-separated: each step runs on every one,
# and a failure on one does not keep it from the next), read from ~/.claude/.env when not already
# set; with none, every step says so and does nothing. An unreachable host never fails the step: it
# prints the host as behind and exits 0 (a host that answers and then fails a step fails it), so the Mac's deploy and restart that call this still
# succeed. WHEEL_LINUX_INSTANCE (default wheel), WHEEL_LINUX_LISTEN (default 127.0.0.1:7420; wheeld takes a loopback address only) and
# WHEEL_LINUX_ARGS (more wheeld arguments) let a check run a throwaway instance beside the real one;
# WHEEL_LINUX_REEXEC=1 makes restart re-execute a wheeld whose source is unchanged.
# Output also goes to ~/Library/Logs/wheel/deploy-linux.log.
set -euo pipefail

STEP="${1:-}"
case "$STEP" in
  deploy | restart | pages | plugins) ;;
  *) echo "usage: linux-server.sh deploy|restart|pages|plugins" >&2; exit 2 ;;
esac
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
setting() { # <name>: its value from the environment, else from ~/.claude/.env
  if [ -n "${!1+set}" ] || [ ! -f "$HOME/.claude/.env" ]; then printf '%s' "${!1:-}"; return; fi
  (set -a; . "$HOME/.claude/.env"; printf '%s' "${!1:-}")
}
HOSTS="$(setting WHEEL_LINUX_HOSTS)"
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
  BUILD_HOST="$(setting WHEEL_BUILD_HOST)"
  [ -n "$BUILD_HOST" ] || fail "set WHEEL_BUILD_HOST (in ~/.claude/.env) to the Linux build machine's ssh destination; this Mac compiles no Linux programs"
  reach="$("${SSH[@]}" "$BUILD_HOST" true 2>&1)" || { say "behind: build machine $BUILD_HOST unreachable ($(printf '%s' "$reach" | tail -1))"; exit 0; }
  commit="$(git -C "$ROOT" rev-parse HEAD)"
  say "building ${commit:0:9} for $TARGET on $BUILD_HOST; cargo's output is in $BUILD_LOG"
  # One checkout and target folder on the build machine, locked so two deploys never mix trees.
  # Only the tar goes to stdout.
  build="$(cat <<'EOF'
set -eo pipefail
cd "$HOME/.cache/wheel-linux-build"
exec 9>.git/build.lock
flock 9
git checkout -q --detach --force "$1" >&2
git clean -fdq >&2
env -u CARGO_TARGET_DIR cargo zigbuild --release --target "$2.2.41" -p wheeld -p wheel-cli -p wheel-commands >&2
tar -cf - -C "target/$2/release" wheeld wheeld-tty wheel wheel-commands -C "$PWD/daemon/linux" wheel-restart
EOF
)"
  BUILT="$(mktemp)"
  trap 'rm -f "$BUILT"' EXIT
  if ! { "${SSH[@]}" "$BUILD_HOST" "git init -q .cache/wheel-linux-build" &&
    GIT_SSH_COMMAND="${SSH[*]}" git -C "$ROOT" push -q -f "$BUILD_HOST:.cache/wheel-linux-build" "$commit:refs/heads/deploy" &&
    "${SSH[@]}" "$BUILD_HOST" "bash -lc $(shq "$build" bash "$commit" "$TARGET")" >"$BUILT"; } 2>"$BUILD_LOG"; then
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
hash="$("$staging/wheeld" --source-hash)-$(cat "$staging/wheel" "$staging/wheel-restart" | sha256sum | cut -c1-8)"
# Held until `staged` names the version, so wheel-restart's pruning never takes it in between.
exec 9>"$root/.lock"
flock 9
[ -e "$root/versions/$hash" ] || mv -T "$staging" "$root/versions/$hash"
ln -sfn "versions/$hash" "$root/staged.new" && mv -T "$root/staged.new" "$root/staged"
echo "staged=$hash"
echo "current=$(basename "$(readlink "$root/current" 2>/dev/null || echo none)")"
echo "pid=$(systemctl --user show -p MainPID --value "$1.service" 2>/dev/null || echo 0)"
EOF
)"
  report="$(remote "$stage" <"$BUILT")" ||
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

if [ "$STEP" = pages ]; then
  PAGE_FILES="$HOME/.wheel/page-files"
  if [ ! -d "$PAGE_FILES" ]; then
    say "no $PAGE_FILES on this Mac yet (its wheeld writes it once restarted); the host keeps its own"
    exit 0
  fi
  "${SSH[@]}" "$HOST" "mkdir -p .wheel/page-files" || fail "could not make the page files folder on the host"
  # A link to nothing is skipped, as wheeld skips it; rsync would fail on it.
  EXCLUDE=(--exclude replaced/)
  for f in "$PAGE_FILES"/*; do
    if [ -L "$f" ] && [ ! -e "$f" ]; then EXCLUDE+=(--exclude "/${f##*/}"); fi
  done
  rsync -a --copy-links "${EXCLUDE[@]}" -e "${SSH[*]}" "$PAGE_FILES/" "$HOST:.wheel/page-files/" ||
    fail "copying the page files to the host failed"
  say "page files copied"
  exit 0
fi

if [ "$STEP" = plugins ]; then
  PLUGINS=(kennel statusline swarmchat)
  STAGING="$(mktemp -d)"
  trap 'rm -rf "$STAGING"' EXIT
  git -C "$ROOT" archive HEAD "${PLUGINS[@]/#/plugins/}" | tar -x -C "$STAGING"
  "${SSH[@]}" "$HOST" "mkdir -p .local/share/$INSTANCE/plugins/wheel" || fail "could not make the plugins folder on the host"
  # Compared by content, so an unchanged file keeps its time and reloads no pane.
  rsync -rlpc --delete -e "${SSH[*]}" "$STAGING/" "$HOST:.local/share/$INSTANCE/plugins/wheel/" ||
    fail "copying the plugins to the host failed"
  link="$(cat <<'EOF'
set -e
store="$HOME/.local/share/$1/plugins/wheel"
dir="$HOME/.wheel/plugins"
mkdir -p "$dir"
shift 2
keep=" "
for id in "$@"; do
  keep="$keep$id "
  # A folder someone installed by hand is theirs: never replaced.
  if [ -e "$dir/$id" ] && [ ! -L "$dir/$id" ]; then echo "kept=$id"; continue; fi
  ln -sfn "$store/plugins/$id" "$dir/$id.new" && mv -T "$dir/$id.new" "$dir/$id"
done
for l in "$dir"/*; do
  [ -L "$l" ] || continue
  case "$(readlink "$l")" in "$store"/*) ;; *) continue ;; esac
  case "$keep" in *" $(basename "$l") "*) ;; *) rm "$l"; echo "unlinked=$(basename "$l")" ;; esac
done
EOF
)"
  report="$(remote "$link" "$LISTEN" "${PLUGINS[@]}" </dev/null)" || fail "linking the plugins on the host failed"
  for u in $(sed -n 's/^unlinked=//p' <<<"$report"); do say "unlinked $u, which this checkout no longer has"; done
  for k in $(sed -n 's/^kept=//p' <<<"$report"); do say "left $k alone: the host's ~/.wheel/plugins/$k is a folder, not a link this deploy made"; done
  out="$(remote 'PATH="$HOME/.local/bin:$PATH" python3 "$HOME/.wheel/plugins/swarmchat/install.py"' </dev/null 2>&1)" || fail "swarmchat's install.py failed on the host: $out"
  # A backend already running keeps its old binary until restarted; one never started starts on first use.
  cli='"$HOME/.local/share/$1/server/current/wheel" --url "ws://$2/ws" --token-file "$HOME/.local/share/$1/token"'
  listing="$(remote "$cli plugin ls --json" "$LISTEN" </dev/null)" || fail "wheel plugin ls failed on the host"
  for id in $(python3 -c 'import json,sys; print(" ".join(p["id"] for p in json.load(sys.stdin) if p["id"] in sys.argv[1:] and p.get("scope") == "machine" and (p.get("backend") or {}).get("state") in ("running", "starting")))' "${PLUGINS[@]}" <<<"$listing"); do
    remote "$cli plugin restart \"\$3\"" "$LISTEN" "$id" </dev/null >/dev/null || fail "restarting the $id backend on the host failed"
    say "restarted the $id backend"
  done
  say "plugins on the host: ${PLUGINS[*]}"
  exit 0
fi

UNIT="$(sed -e "s|@INSTANCE@|$INSTANCE|g" -e "s|@LISTEN@|$LISTEN|g" -e "s|@ARGS@|${ARGS:+ $ARGS}|g" "$ROOT/daemon/linux/wheeld.service.in")"
# The staged version's own restart step (daemon/linux/wheel-restart), the one `server_update` runs.
restart='s="$HOME/.local/share/$1/server/staged/wheel-restart"; [ -f "$s" ] || { echo "error=$s is missing; make deploy-linux stages it"; exit 0; }; exec bash "$s" "$@"'
report="$(remote "$restart" "$LISTEN" "$UNIT" "$REEXEC" </dev/null)" || fail "restart failed on the host"
field() { sed -n "s/^$1=//p" <<<"$report"; }
[ -z "$(field warning)" ] || say "warning: $(field warning)"
[ -z "$(field unit)" ] || say "$(field unit)"
[ -z "$(field pruned)" ] || say "deleted $(field pruned) old server version(s)"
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
