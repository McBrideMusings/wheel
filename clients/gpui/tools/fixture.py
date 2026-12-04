"""A throwaway wheeld with a six-pane space, for running and checking the GPUI client.

Every program it runs is the repository's own debug build, from the same proto crate the client is
built with (an installed Wheel.app can speak an older protocol, which the client refuses). wheeld and
`wheel` are copied out and ad-hoc signed, so a rebuild cannot stop them. Nothing here touches the
real wheeld.
"""
import contextlib, json, os, pathlib, shlex, shutil, socket, subprocess, tempfile, time

REPO = pathlib.Path(__file__).resolve().parents[3]
# The repository's cargo target directory: the client's own CARGO_TARGET_DIR is another workspace's.
TARGET = pathlib.Path(os.environ.get('WHEEL_FIXTURE_TARGET', REPO / 'target'))
# `-p wheeld` builds every binary of that package, `wheel-fake-agent` included.
BUILD = 'cargo build -p wheeld -p wheel-cli -p wheelhouse -p wheel-runner -p turn-feed --bins'
# The plugin panes the check opens in the GPUI client, one after another in one pane, as `<plugin>/<pane>`:
# the Wheelhouse views, the component gallery whole, the runner, the turn feed and kennel's Harness pane.
PLUGIN_PANES = ['wheelhouse/beads', 'wheelhouse/issues', 'wheelhouse/repo', 'wheelhouse/graph', 'gallery/gallery', 'wheelhouse/prs',
                'wheelhouse/diff', 'wheelhouse/project', 'wheelhouse/queue', 'runner/runner', 'turn-feed/feed', 'kennel/kennel']
# The rows of the `tall` plugin's one pane.
TALL_ROWS = 80


def build():
    """Build every program the fixture runs, from the repo root (cargo reads .cargo/config.toml
    there); `make check` and `make run` call it first, so a stale build never reaches the check."""
    subprocess.run(shlex.split(BUILD), cwd=REPO, env={**os.environ, 'CARGO_TARGET_DIR': str(TARGET)}, check=True)


def built(name):
    """The debug build of `name` under `TARGET`; the agent pane's `wheel-fake-agent` is the
    daemon's scripted stand-in for Claude Code (the same stream-json wire, no model calls)."""
    path = TARGET / 'debug' / name
    if not path.exists():
        raise FileNotFoundError(f'{path} is missing: run `make -C clients/gpui fixture-binaries`')
    return path


def machine_file():
    """The machine file: remote access on an ephemeral loopback port (the Devices page and the
    pairing window get a code to show) and the title buttons."""
    return '[remote]\nlisten = "127.0.0.1:0"\n\n' + TITLE_MACHINE


# The machine's `[[title.button]]` entries (ADR-0037): `build` with a state command that recolours
# and badges it every second, `vpn` with a command, and the built-in pin hidden.
TITLE_MACHINE = '''[[title.button]]
id = "build"
icon = "hammer"
tip = "Build"
command = "echo machine-build > build.txt"
state = "echo '{\\"icon\\":\\"hammer.fill\\",\\"tint\\":\\"green\\",\\"badge\\":\\"2\\"}'"
every = 1

[[title.button]]
id = "vpn"
icon = "lock"
tip = "VPN"
command = "echo machine-pressed > pressed.txt"

[[title.button]]
id = "pin"
hidden = true

'''
# The project's entries: `vpn` replaces the machine's in place, on the right with its own command;
# `deploy` has no command, so it is an indicator.
TITLE_PROJECT = '''
[[title.button]]
id = "vpn"
icon = "lock.open"
side = "right"
tip = "Project VPN"
command = "echo project-pressed > pressed.txt"

[[title.button]]
id = "deploy"
icon = "shippingbox"
'''


# A `gh` for the Issues, PRs and Repo panes: the plugin's backend asks it for the repository, its issues and its open PRs.
FAKE_GH = '''#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
def pr(n, title, author, draft):
    return {"number": n, "title": title, "headRefName": "fx-%d" % n, "isDraft": draft, "mergeable": "MERGEABLE", "updatedAt": "2026-11-01T00:00:00Z",
            "reviewDecision": None, "url": "https://github.com/o/fixture/pull/%d" % n, "additions": 12, "deletions": 3, "changedFiles": 2, "bodyText": "",
            "author": {"login": author, "__typename": "User"}, "assignees": {"nodes": []}, "reviewRequests": {"nodes": []}, "labels": {"nodes": []},
            "reviews": {"nodes": []}, "comments": {"nodes": []}, "reviewThreads": {"nodes": []},
            "commits": {"totalCount": 1, "nodes": [{"commit": {"committedDate": "2026-11-01T00:00:00Z", "statusCheckRollup": {"state": "SUCCESS"}}}]}}
if args[:2] == ["api", "graphql"] and any("pullRequests(states:OPEN" in a for a in args):
    nodes = [pr(31, "Fix the crash on open", "me", False), pr(32, "Dark mode", "ann", True)]
    print(json.dumps({"data": {"repository": {"pullRequests": {"pageInfo": {"hasNextPage": False, "endCursor": None}, "nodes": nodes}}}}))
elif args[:2] == ["repo", "view"]:
    print("o/fixture")
elif args[:2] == ["api", "user"]:
    print("me")
elif args[:2] == ["pr", "list"]:
    # The Repo pane's branch rows: no branch of the fixture has a PR.
    print("[]")
elif args[:2] == ["issue", "list"]:
    print(json.dumps([{"number": n, "title": t, "state": "OPEN", "labels": [{"name": l}], "assignees": [], "author": {"login": "ann"}, "body": "",
                       "url": "https://github.com/o/fixture/issues/%d" % n, "updatedAt": "2026-11-01T00:00:00Z"}
                      for n, t, l in [(21, "Crash on open", "bug"), (22, "Add dark mode", "feature")]]))
else:
    sys.stderr.write("fake gh: no answer for %s\\n" % " ".join(args))
    sys.exit(1)
'''


# A `kennel` for kennel's Harness pane, which opens on its Routes view: `kennel route list` and `kennel which`.
FAKE_KENNEL = '''#!/bin/sh
case "$1 $2" in
"route list") printf 'Routes\\n  /tmp/fixture-route → fixture\\nProfiles\\n  fixture  /tmp/fixture-home\\n' ;;
"which "*) printf 'profile\\tfixture\\nhome\\t/tmp/fixture-home\\n' ;;
*) echo "fake kennel: no answer for $*" >&2; exit 1 ;;
esac
'''


def wheelhouse_project(root):
    """The folder the Wheelhouse plugin panes are opened on: a git repository with an origin and a
    beads database holding a three-bead epic, so Beads, Issues and Repo each have rows to draw."""
    project = root / 'wheelhouse-project'
    project.mkdir()
    # The artifact the `embeds/web` plugin pane's WebView names, committed so the Repo pane shows a clean tree.
    (project / 'embedded').mkdir()
    (project / 'embedded/index.html').write_text('<!doctype html><html><meta charset="utf-8"><title>Embedded artifact</title><h1>Embedded artifact</h1></html>')
    # The Runner pane lists its one `[runner]` command.
    (project / 'wheel.toml').write_text('[artifacts.embedded]\npath="embedded"\n\n[runner]\nfixture-list = "ls"\n')
    git = lambda *a: subprocess.run(['git', '-C', str(project), *a], check=True, capture_output=True)  # noqa: E731
    git('init', '-q', '-b', 'main')
    git('remote', 'add', 'origin', 'https://github.com/o/fixture.git')
    git('add', '-A')
    git('-c', 'user.name=fixture', '-c', 'user.email=fixture@example.com', 'commit', '-q', '--allow-empty', '-m', 'first')
    bd = lambda *a: subprocess.run(['bd', *a], cwd=project, check=True, stdin=subprocess.DEVNULL, capture_output=True, text=True).stdout  # noqa: E731
    bd('init', '--quiet', '--prefix', 'fx')
    epic = json.loads(bd('create', 'Fixture epic', '--type', 'epic', '--json'))['id']
    slices = [json.loads(bd('create', title, '--parent', epic, '--json'))['id'] for title in ['First slice', 'Second slice']]
    # The Graph pane draws this one edge: the second slice waits on the first.
    bd('dep', 'add', slices[1], slices[0])
    return project


def usage_readings():
    """What `wheeld --usage-fixture` reads: two Claude logins (one signed out) and a Codex Pro Lite login."""
    now = int(time.time())
    iso = lambda t: time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(t))  # noqa: E731
    return json.dumps({'accounts': [
        {'name': '.claude', 'five_hour': {'utilization': 3, 'resets_at': iso(now + 7200)}, 'seven_day': {'utilization': 86, 'resets_at': iso(now + 3 * 86400)}},
        {'name': '.claude-work', 'not_logged_in': 'signed out: open Claude Code with /h/.claude-work to sign in again'},
        {'name': '.codex-work', 'agent': 'codex', 'plan_type': 'prolite',
         'rate_limit': {'primary_window': {'used_percent': 92, 'limit_window_seconds': 604800, 'reset_at': now + 5 * 86400}, 'secondary_window': None}},
    ]})


def html_page(title):
    """The HTML artifact's page under `title`; the check rewrites it to see the pane reload."""
    return f'''<!doctype html><html><meta charset="utf-8"><title>{title}</title>
<style>body{{background:#e9eee8;color:#1c3027;font:18px/1.6 system-ui;padding:22px}}</style>
<h1>{title}</h1><p>Served by the fixture wheeld into the client's WKWebView pane.</p>
<script src=".wheel/client.js"></script><script>wheel.set('seen', {{ok: true, title: document.title}})</script></html>'''


def browser_page(name, title):
    """A file page for the browser pane: it names itself, writes two console lines and has one headline."""
    return f'''<!doctype html><html><meta charset="utf-8"><title>{title}</title>
<style>body{{background:#f4efe6;color:#2b2118;font:20px/1.5 system-ui;padding:24px}}h1{{margin:0 0 12px;font-size:28px}}</style>
<h1 id="headline">{title}</h1><p class="note">A file page the fixture wrote for the browser pane ({name}).</p>
<script>console.log('hello from {name}'); console.warn('careful from {name}');</script></html>'''


@contextlib.contextmanager
def fixture():
    """Yield (env, info). `env` carries WHEEL_URL, WHEEL_TOKEN_FILE and WHEEL_CLIENT_SPACE."""
    env = os.environ.copy()
    for key in ['WHEEL_PANE', 'WHEEL_SPACE', 'WHEEL_SPACE_DIR']:
        env.pop(key, None)
    # A short root under /tmp: the agent footer shows the project's directory and the stand-in's
    # home side by side, and the check's wide pane fits both whole.
    with tempfile.TemporaryDirectory(prefix='wgf-', dir='/tmp') as temp:
        root = pathlib.Path(temp)
        project = root / 'project'
        page = project / 'html'
        page.mkdir(parents=True)
        # The page calls the daemon through `.wheel/client.js`: `wheel artifact state <pane> seen` reads what it stored.
        (page / 'index.html').write_text(html_page('Fixture artifact'))
        pages = root / 'pages'
        pages.mkdir()
        (pages / 'one.html').write_text(browser_page('one', 'Fixture page one'))
        (pages / 'two.html').write_text(browser_page('two', 'Fixture page two'))
        (project / 'wheel.toml').write_text(f'[artifacts.fixture-html]\npath="html"\n\n[artifacts.fixture-page]\npath="html"\n\n[runner]\nfixture-echo = "echo FIXTURE-RUNNER"\n' + TITLE_PROJECT)
        (root / 'machine.toml').write_text(machine_file())
        # The Wheelhouse and gallery packages, installed the way a machine installs one: a folder beside the machine file.
        (root / 'plugins').mkdir()
        (root / 'plugins/wheelhouse').symlink_to(REPO / 'plugins/wheelhouse')
        (root / 'plugins/gallery').symlink_to(REPO / 'plugins/gallery')
        for name in ['runner', 'turn-feed', 'kennel']:
            (root / f'plugins/{name}').symlink_to(REPO / f'plugins/{name}')
        # The runner's runs and the turn feed's posts stay in the fixture, never in ~/.wheel.
        env.update(WHEEL_RUNNER_DIR=str(root / 'runs'), TURN_FEED_DIR=str(root / 'turn-feed'))
        # A plugin whose one pane is `TALL_ROWS` Text rows and nothing that fills the pane, so the pane scrolls as a whole.
        (root / 'plugins/tall/panes').mkdir(parents=True)
        (root / 'plugins/tall/wheel-plugin.toml').write_text('[plugin]\nid = "tall"\nversion = "0.1.0"\n\n[[pane]]\nid = "tall"\ntitle = "Tall"\nscript = "panes/tall.luau"\n')
        (root / 'plugins/tall/panes/tall.luau').write_text(
            'local function init(previous) return previous or {} end\n'
            'local function update(state, msg) end\n'
            'local function view(state, data)\n'
            f'    local rows = {{}}\n    for i = 1, {TALL_ROWS} do rows[i] = ui.Text("Row " .. i) end\n'
            '    return ui.Column(rows)\n'
            'end\n'
            'return { init = init, update = update, view = view }\n')
        # A plugin that counts presses of its button, keeping the count across a hot reload, so a
        # `wheel pane reload` that runs the script from the top shows the count back at 0.
        (root / 'plugins/counter/panes').mkdir(parents=True)
        (root / 'plugins/counter/wheel-plugin.toml').write_text('[plugin]\nid = "counter"\nversion = "0.1.0"\n\n[[pane]]\nid = "counter"\ntitle = "Counter"\nscript = "panes/counter.luau"\n')
        (root / 'plugins/counter/panes/counter.luau').write_text(
            'local function init(previous) return previous or { count = 0 } end\n'
            'local function update(state, msg)\n'
            '    if msg.type == "add" then state.count = state.count + 1 end\n'
            '    return state\n'
            'end\n'
            'local function view(state, data)\n'
            '    return ui.Column({ ui.Text("Count " .. state.count), ui.Button{ child = ui.Text("Add"), action = { type = "add" } } })\n'
            'end\n'
            'return { init = init, update = update, view = view }\n')
        # A plugin whose one view (ADR-0064) counts presses of Add, and whose Break errors in
        # `update`, so the view keeps its last good render with the error.
        (root / 'plugins/board/views').mkdir(parents=True)
        (root / 'plugins/board/wheel-plugin.toml').write_text('[plugin]\nid = "board"\nversion = "0.1.0"\n\n[[view]]\nid = "main"\ntitle = "Board"\nicon = "square.grid.3x3"\nscript = "views/main.luau"\n')
        (root / 'plugins/board/views/main.luau').write_text(
            'local function init(previous) return previous or { count = 0 } end\n'
            'local function update(state, msg)\n'
            '    if msg.type == "break" then error("board broke") end\n'
            '    if msg.type == "add" then state.count = state.count + 1 end\n'
            '    return state\n'
            'end\n'
            'local function view(state, data)\n'
            '    return ui.Column({ ui.Text("Board " .. state.count), ui.Button{ child = ui.Text("Add"), action = { type = "add" } }, ui.Button{ child = ui.Text("Break"), action = { type = "break" } }, ui.Map{ latitude = 51.5, longitude = -0.12, span = 0.2 } })\n'
            'end\n'
            'return { init = init, update = update, view = view }\n')
        # A plugin whose script owns its dialogs and its Table's selection, as SwiftUI leaves them
        # to the page: buttons present an Alert and a ConfirmationDialog, their buttons and
        # dismissAction close them, and the Table's selectAction and rowAction land in the state.
        (root / 'plugins/dialogs/panes').mkdir(parents=True)
        (root / 'plugins/dialogs/wheel-plugin.toml').write_text('[plugin]\nid = "dialogs"\nversion = "0.1.0"\n\n[[pane]]\nid = "dialogs"\ntitle = "Dialogs"\nscript = "panes/dialogs.luau"\n')
        (root / 'plugins/dialogs/panes/dialogs.luau').write_text(
            'local function init(previous) return previous or { alert = false, dialog = false, selected = { "a" } } end\n'
            'local function update(state, msg)\n'
            '    if msg.type == "show" then state[msg.which] = true\n'
            '    elseif msg.type == "chose" then state.chose = msg.button\n'
            '    elseif msg.type == "dismiss" then state[msg.which] = false\n'
            '    elseif msg.type == "select" then state.selected = msg.ids\n'
            '    elseif msg.type == "open" then state.opened = msg.id end\n'
            '    return state\n'
            'end\n'
            'local function row(id, title) return { id = id, path = id, depth = 0, cells = { { key = "title", text = title } } } end\n'
            'local function view(state, data)\n'
            '    return ui.Column({\n'
            '        ui.Button{ child = ui.Text("Show alert"), action = { type = "show", which = "alert" } },\n'
            '        ui.Button{ child = ui.Text("Show dialog"), action = { type = "show", which = "dialog" } },\n'
            '        ui.Alert{ title = "Delete?", message = "This cannot be undone.", presented = state.alert,\n'
            '            buttons = { { title = "Delete", role = "destructive", action = { type = "chose", button = "delete" } }, { title = "Cancel", role = "cancel", action = { type = "chose", button = "cancel" } } },\n'
            '            dismissAction = { type = "dismiss", which = "alert" } },\n'
            '        ui.ConfirmationDialog{ title = "Discard?", presented = state.dialog,\n'
            '            buttons = { { title = "Discard", role = "destructive", action = { type = "chose", button = "discard" } } },\n'
            '            dismissAction = { type = "dismiss", which = "dialog" } },\n'
            '        ui.Table{ columns = { { key = "title", label = "Title" } }, sections = { { title = "", count = 3, rows = { row("a", "Alpha"), row("b", "Beta"), row("c", "Gamma") } } },\n'
            '            selected = state.selected, selectAction = { type = "select" }, rowAction = { type = "open" }, modifiers = { { frame = { height = 120 } } } },\n'
            '    })\n'
            'end\n'
            'return { init = init, update = update, view = view }\n')
        # A plugin whose page embeds a terminal and an agent pane by id, each id typed into a field,
        # so the check names the panes it makes (ADR-0042).
        (root / 'plugins/embeds/panes').mkdir(parents=True)
        (root / 'plugins/embeds/wheel-plugin.toml').write_text('[plugin]\nid = "embeds"\nversion = "0.1.0"\n\n[[pane]]\nid = "embeds"\ntitle = "Embeds"\nscript = "panes/embeds.luau"\n\n'
                                                              '[[pane]]\nid = "web"\ntitle = "Web embeds"\nscript = "panes/web.luau"\n')
        (root / 'plugins/embeds/panes/embeds.luau').write_text(
            'local function init(previous) return previous or { term = "", agent = "" } end\n'
            'local function update(state, msg)\n'
            '    if msg.type == "set" then state[msg.which] = msg.value end\n'
            '    return state\n'
            'end\n'
            'local function view(state, data)\n'
            '    return ui.Column({\n'
            '        ui.TextField{ label = "Terminal pane", value = state.term, variant = "shortText", on_change = { type = "set", which = "term" } },\n'
            '        ui.TextField{ label = "Agent pane", value = state.agent, variant = "shortText", on_change = { type = "set", which = "agent" } },\n'
            '        ui.Row{ ui.Terminal{ pane = state.term, height = 160 }, ui.AgentChat{ pane = state.agent, height = 360 }, align = "start" },\n'
            '    })\n'
            'end\n'
            'return { init = init, update = update, view = view }\n')
        # Its second pane: a WebView whose url and artifact are typed into fields, a Map with two pins,
        # and rows below them so the page scrolls them out of view (ADR-0047).
        (root / 'plugins/embeds/panes/web.luau').write_text(
            'local function init(previous) return previous or { url = "", artifact = "" } end\n'
            'local function update(state, msg)\n'
            '    if msg.type == "set" then state[msg.which] = msg.value end\n'
            '    return state\n'
            'end\n'
            'local function view(state, data)\n'
            '    local rows = {}\n    for i = 1, 40 do rows[i] = ui.Text("Below the map " .. i) end\n'
            '    return ui.Column({\n'
            '        ui.TextField{ label = "Web url", value = state.url, variant = "shortText", on_change = { type = "set", which = "url" } },\n'
            '        ui.TextField{ label = "Web artifact", value = state.artifact, variant = "shortText", on_change = { type = "set", which = "artifact" } },\n'
            '        ui.WebView{ url = state.url, artifact = state.artifact, height = 200 },\n'
            '        ui.Map{ latitude = 51.5, longitude = -0.12, span = 0.2, markers = { { title = "Fixture pin", latitude = 51.5, longitude = -0.12 }, { title = "Second pin", latitude = 51.52, longitude = -0.1 } } },\n'
            '        ui.Column(rows),\n'
            '    })\n'
            'end\n'
            'return { init = init, update = update, view = view }\n')
        # Two plugins whose script fails to load: one with a long error, one with a short one.
        for name, source in [('errlong1', 'error("' + 'a very long script failure, '*12 + '")\n'), ('errshort', 'error("x")\n')]:
            (root / f'plugins/{name}/panes').mkdir(parents=True)
            (root / f'plugins/{name}/wheel-plugin.toml').write_text(f'[plugin]\nid = "{name}"\nversion = "0.1.0"\n\n[[pane]]\nid = "{name}"\ntitle = "Sample"\nscript = "panes/{name}.luau"\n')
            (root / f'plugins/{name}/panes/{name}.luau').write_text(source)
        wheelhouse = wheelhouse_project(root)
        (root / 'usage.json').write_text(usage_readings())
        # `claude` on the daemon's PATH is the stand-in, so a pane shown as a terminal resumes its
        # conversation in it (`claude --resume <id>`) and wheeld finds it there for the switch back.
        (root / 'bin').mkdir()
        (root / 'bin/claude').symlink_to(built('wheel-fake-agent'))
        (root / 'bin/gh').write_text(FAKE_GH)
        (root / 'bin/gh').chmod(0o755)
        (root / 'bin/kennel').write_text(FAKE_KENNEL)
        (root / 'bin/kennel').chmod(0o755)
        # The runner plugin's backend is `wheel-runner backend` on PATH: this build, not an installed one.
        (root / 'bin/wheel-runner').symlink_to(built('wheel-runner'))
        env['PATH'] = f"{root / 'bin'}:{env.get('PATH', '')}"
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        url = f'ws://127.0.0.1:{port}/ws'
        token = root / 'support/token'
        for executable in ['wheeld', 'wheel']:
            shutil.copy2(built(executable), root / executable)
        for executable in ['wheeld', 'wheel']:
            subprocess.run(['codesign', '--force', '--sign', '-', str(root / executable)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)

        def cli(*args):
            return subprocess.check_output([str(root / 'wheel'), '--url', url, '--token-file', str(token), *args], env=env, text=True, timeout=40).strip()

        def tree(space):
            return next(s for s in json.loads(cli('status', '--json'))['spaces'] if s['id'] == space)

        log = open(root / 'daemon.log', 'a')
        running = []

        def start():
            daemon = subprocess.Popen([str(root / 'wheeld'), '--listen', f'127.0.0.1:{port}', '--support-dir', str(root / 'support'),
                '--machine-file', str(root / 'machine.toml'), '--log-dir', str(root / 'logs'), '--usage-fixture', str(root / 'usage.json')], env=env, stdout=log, stderr=log)
            running.append(daemon)
            for _ in range(100):
                if daemon.poll() is not None:
                    raise RuntimeError(f'fixture daemon exited: {daemon.returncode}')
                if token.exists():
                    try:
                        with socket.create_connection(('127.0.0.1', port), .1):
                            return daemon
                    except OSError:
                        pass
                time.sleep(.1)
            raise TimeoutError('fixture daemon did not start')

        def stop():
            daemon = running[-1]
            daemon.terminate()
            try:
                daemon.wait(timeout=10)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()

        def restart(down_for=0.0):
            """Stop the daemon, wait `down_for` seconds with nothing listening, start it again on the same port and support dir."""
            stop()
            time.sleep(down_for)
            return start().pid

        daemon = start()
        try:
            space = cli('space', 'new', str(project)).splitlines()[-1]
            web = tree(space)['root']['id']
            cli('pane', 'kind', web, 'web', '--artifact', 'fixture-html')
            term_pane = cli('pane', 'split', web, 'right').splitlines()[-1]
            cli('pane', 'kind', term_pane, 'terminal')
            browser = cli('pane', 'split', term_pane, 'down').splitlines()[-1]
            cli('pane', 'kind', browser, 'browser', '--page', 'about:blank')
            term2_pane = cli('pane', 'split', web, 'down').splitlines()[-1]
            cli('pane', 'kind', term2_pane, 'terminal')
            web2 = cli('pane', 'split', term2_pane, 'down').splitlines()[-1]
            cli('pane', 'kind', web2, 'web', '--artifact', 'fixture-page')
            cli('config', 'set', 'agent.claude.command', str(built('wheel-fake-agent')), '--machine')
            # The stand-in keeps its conversations where Claude Code would, so it gets a home of its own
            # and nothing the check writes reaches ~/.claude/projects.
            claude_home = root / 'claude-home'
            claude_home.mkdir()
            cli('config', 'set', 'agent.claude.home', str(claude_home), '--machine')
            cli('config', 'set', 'usage.agents', 'claude,codex', '--machine')
            # A Codex pane runs the same stand-in as `codex app-server`, its threads in a home of its own.
            codex_home = root / 'codex-home'
            codex_home.mkdir()
            cli('config', 'set', 'agent.codex.command', str(built('wheel-fake-agent')), '--machine')
            cli('config', 'set', 'agent.codex.home', str(codex_home), '--machine')
            agent_pane = cli('pane', 'split', browser, 'down').splitlines()[-1]
            started = json.loads(cli('pane', 'start', agent_pane, 'agent', '--agent', 'claude'))

            def terminals(node):
                if node.get('node') == 'pane':
                    return [node] if node.get('kind') == 'terminal' else []
                return terminals(node['a']) + terminals(node['b'])
            markers = {}
            for n, node in enumerate(terminals(tree(space)['root'])):
                marker = f'terminal-{42 + n}'
                markers[node['id']] = marker
                cli('term', 'send', node['term'], "stty -echo; printf '\\033[2J\\033[H\\033[32m%s\\033[0m\\r\\n' " + marker + "; while IFS= read -r line; do printf 'PTY:%s\\r\\n' \"$line\"; done", '--enter')
                cli('term', 'read', node['term'], '--until', marker, '--timeout', '10')
            second_dir = root / 'project2'
            second_dir.mkdir()
            second_session = cli('session', 'new', 'Second').splitlines()[-1]
            second_space = cli('space', 'new', str(second_dir), '--name', 'other', '--session', second_session).splitlines()[-1]
            env.update(WHEEL_CLIENT_SECOND_SESSION=second_session, WHEEL_CLIENT_SECOND_SPACE=second_space)
            # A third session holds one space on the Wheelhouse project with one empty pane, which the check
            # moves through each of `PLUGIN_PANES` as a plugin pane.
            plugins_session = cli('session', 'new', 'Plugins').splitlines()[-1]
            plugins_space = cli('space', 'new', str(wheelhouse), '--name', 'wheelhouse', '--session', plugins_session).splitlines()[-1]
            env.update(WHEEL_CLIENT_PLUGINS_SESSION=plugins_session, WHEEL_CLIENT_PLUGINS_PANE=tree(plugins_space)['root']['id'], WHEEL_CLIENT_PLUGIN_PANES=json.dumps(PLUGIN_PANES), WHEEL_CLIENT_TALL_ROWS=str(TALL_ROWS))
            env.update(WHEEL_URL=url, WHEEL_TOKEN_FILE=str(token), WHEEL_CLIENT_SPACE=space, WHEEL_CLIENT_CLI=str(root / 'wheel'), WHEEL_CLIENT_MARKERS=json.dumps(markers),
                       WHEEL_CLIENT_AGENT_PANE=agent_pane, WHEEL_CLIENT_AGENT=started['agent'], WHEEL_CLIENT_HTML=str(page), WHEEL_CLIENT_PAGES=str(pages))
            info = dict(space=space, daemon_pid=daemon.pid, port=port, panes=dict(web=web, terminal=term_pane, browser=browser, terminal2=term2_pane, web2=web2, agent=agent_pane),
                        root=root, claude_home=claude_home, saved_tree=lambda: tree(space)['root'], daemon_alive=lambda: running[-1].poll() is None, restart=restart)
            yield env, info
        finally:
            stop()
            log.close()


if __name__ == '__main__':
    build()
