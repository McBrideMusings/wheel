#!/usr/bin/env bash
# § Performance: what a heavy version of each component costs a frame: the `stress` fixture plugin
# (tools/fixtures/plugins/stress) in the hidden app. Per component, PERF_PRESSES presses that change
# its data; each press's worst frame is read from `/metrics`, and the median of them is judged
# against PERF_LIMIT_MS. A name in COMPONENTS with no heavy version and no reason below fails.
#
#   perf-components.sh [component ...]
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

LIMIT="${PERF_LIMIT_MS:-16.7}"
PRESSES="${PERF_PRESSES:-10}"
mkdir -p "$INST/plugins" "$SCR/proj"
ln -s "$REPO/tools/fixtures/plugins/stress" "$INST/plugins/stress"
: >"$INST/wheel.toml"
start_daemon
SPACE="$(w space new --dir "$SCR/proj")"
PANE="$(w pane ls | awk -v s="$SPACE" '$1 == s {print $2; exit}')"
w pane kind "$PANE" plugin --plugin stress --plugin-pane main >/dev/null
launch_app "WHEEL_CLIENT_SPACE=$SPACE"

python3 - "$REPO/clients/gpui/plugin-view/src/draw.rs" "http://127.0.0.1:$DEBUG_PORT" "$INST/token" "$PANE" "$LIMIT" "$PRESSES" "$@" <<'PY'
import json, re, sys, time, urllib.parse, urllib.request

source, base, token_file, pane, limit, presses, only = *sys.argv[1:7], sys.argv[7:]
limit, presses = float(limit), int(presses)
EXEMPT = {
    "WebView": "drawn by WebKit", "Map": "drawn by MapKit", "Video": "drawn by AVFoundation", "VideoStream": "drawn outside the page",
    "AgentChat": "needs a live agent; project-perf's chat scenario covers it", "Terminal": "needs a live terminal",
    "Popover": "opens only on a click, which a hidden app has no route to", "AudioPlayer": "draws a placeholder", "Unsupported": "draws a placeholder",
}
names = re.findall(r'"(\w+)"', re.search(r"pub const COMPONENTS[^=]*=\s*&\[(.*?)\];", open(source).read(), re.S).group(1))
auth = {"Authorization": "Bearer " + open(token_file).read().strip()}

def post(route, **query):
    req = urllib.request.Request(f"{base}/{route}?{urllib.parse.urlencode(query)}", method="POST", headers=auth, data=b"")
    return json.load(urllib.request.urlopen(req, timeout=120))

def plugin(action, **query):
    return post("plugin", pane=pane, action=action, **query)

def until(test, seconds=60):
    end = time.time() + seconds
    while time.time() < end:
        try:
            got = test()
            if got: return got
        except (OSError, ValueError, KeyError, StopIteration):
            pass
        time.sleep(0.2)

def controls():
    cs = plugin("state")["components"]
    field = next(c["id"] for c in cs if c.get("type") == "TextField")
    button = next(c["id"] for c in cs if c.get("type") == "Button")
    return field, button

ids = until(controls)
if not ids:
    sys.exit("FAIL the stress pane never drew")
field, button = ids

def frames_after(act):
    """Every frame the window drew for `act`: waits for the pane to draw, then for it to settle."""
    before = plugin("state")["perf"]
    post("metrics", action="start")
    act()
    drew = until(lambda: plugin("state")["perf"]["frames"] > before["frames"], 30)
    time.sleep(0.5)
    report = post("metrics", action="stop")
    built = plugin("state")["perf"]["built"] - before["built"]
    return report["frame_ms"]["max"] if drew and report["frames"] else None, built

def measure(name):
    plugin("set", component=field, value=name)
    drawn = until(lambda: any(c.get("type") == name for c in plugin("state")["components"]), 30)
    if not drawn:
        return None, f"no {name} in the pane's tree"
    time.sleep(1)
    worst = []
    for _ in range(presses):
        ms, built = frames_after(lambda: plugin("press", component=button))
        if ms is None or built <= 0:
            return None, f"a press drew nothing (built {built})"
        worst.append(ms)
    worst.sort()
    return worst[len(worst) // 2], f"worst of all {worst[-1]:.1f}"

# The control: if an almost empty page is over the limit, the machine is too loaded to judge anything.
control = []
for _ in range(presses):
    ms, _built = frames_after(lambda: plugin("press", component=button))
    control.append(ms or 0)
control.sort()
idle = control[len(control) // 2]
print(f"control (empty page): {idle:.1f} ms")
if idle >= limit:
    sys.exit(f"FAIL not judged: an empty page already takes {idle:.1f} ms; run it on a less loaded machine")

failed = []
for name in only or names:
    if name in EXEMPT:
        print(f"skip {name:20} {EXEMPT[name]}")
        continue
    ms, note = measure(name)
    ok = ms is not None and ms <= limit
    if not ok:
        failed.append(name)
    print(f"{'ok  ' if ok else 'FAIL'} {name:20} {'   -' if ms is None else f'{ms:7.1f}'} ms  {note}", flush=True)
print(f"{len(failed)} over {limit} ms or unmeasured: {', '.join(failed)}" if failed else f"ok   every component within {limit} ms")
sys.exit(bool(failed))
PY
