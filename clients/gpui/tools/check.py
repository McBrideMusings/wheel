#!/usr/bin/env python3
"""Hidden regression check: the client against a fixture wheeld. Never shows a window."""
import hashlib, json, os, pathlib, plistlib, re, shutil, subprocess, sys, time

here = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(here))
from fixture import fixture  # noqa: E402

out = here.parent / 'target/check'
out.mkdir(parents=True, exist_ok=True)
# The check copy `build.py release --check` makes: the bundle as installed, plus the check.
app = here.parent / 'target/app/check/Wheel.app/Contents/MacOS'
host = app / 'wheel-gpui-check'
contents = app.parent


def bundled_server():
    """The server the app carries, as the acceptance names it: the .wheelserver bundle, signed, its
    script and its plist whose SourceHash is the bundled wheeld's own `--source-hash`."""
    read = lambda path: plistlib.loads(path.read_bytes())  # noqa: E731
    info = read(contents / 'Resources/WheelDaemon.plist')
    server = contents / 'Helpers' / f"{info['ServerName']}.wheelserver"
    wheeld = server / 'Contents/MacOS/wheeld'
    source = subprocess.run([str(wheeld), '--source-hash'], check=True, capture_output=True, text=True).stdout.strip()
    signed = subprocess.run(['codesign', '--verify', '--strict', str(server)], capture_output=True, text=True)
    bundle_id = read(server / 'Contents/Info.plist')['CFBundleIdentifier']
    assert source == info['SourceHash'], f'WheelDaemon.plist says {info["SourceHash"]}, the bundled wheeld says {source}'
    assert signed.returncode == 0, f'codesign --verify: {signed.stderr}'
    assert (contents / 'Resources/wheel-server.sh').exists() and (contents / 'Helpers/wheel').exists() and (contents / 'Helpers/wheel-commands').exists()
    assert bundle_id == info['Label'], f'the server bundle is {bundle_id}, the agent label {info["Label"]}'
    return dict(server=str(server), label=info['Label'], instance=info['Instance'], listen=info['Listen'], source=source, signed=True, icon=(server / 'Contents/Resources/ServerIcon.icns').exists())


def app_bundle():
    """The app bundle as `tools/build.py release` makes it: its plist, its icon and its signature."""
    plist = plistlib.loads((contents / 'Info.plist').read_bytes())
    verified = subprocess.run(['codesign', '--verify', '--strict', str(contents.parent)], capture_output=True, text=True)
    signer = subprocess.run(['codesign', '--display', '--verbose=2', str(contents.parent)], capture_output=True, text=True).stderr
    assert plist['CFBundleIdentifier'] == 'com.piercemakes.wheel' and plist['CFBundleName'] == 'Wheel', plist
    assert (contents / 'Resources' / f"{plist['CFBundleIconFile']}.icns").exists(), 'no app icon'
    assert verified.returncode == 0, f'codesign --verify of the app: {verified.stderr}'
    return dict(bundle_id=plist['CFBundleIdentifier'], name=plist['CFBundleName'], category=plist['LSApplicationCategoryType'],
                icon=plist['CFBundleIconFile'], signed=True, authority=next((l.split('=', 1)[1] for l in signer.splitlines() if l.startswith('Authority=')), 'ad hoc'))


def progress(log_path):
    """The host's latest output: host.log's size and the newest file it wrote in the results folder."""
    newest = (0.0, 'nothing')
    for entry in os.scandir(out):
        try:
            if entry.is_file():
                newest = max(newest, (entry.stat().st_mtime, entry.name))
        except FileNotFoundError:  # restart.request goes while the folder is read
            pass
    return pathlib.Path(log_path).stat().st_size, newest[1], newest[0]


with fixture() as (env, info):
    # A server list of the check's own, empty: the app's directory never dials the person's hosts.
    (out / 'servers.json').unlink(missing_ok=True)
    env.update(WHEEL_MUTE='1', WHEEL_CLIENT_RESULTS=str(out), WHEEL_GPUI_SERVERS_FILE=str(out / 'servers.json'),
               # What Restart Server runs for a wheeld the client did not install: the check reads the two files.
               WHEEL_SERVER_STOP=f'touch {out / "server.stop"}', WHEEL_SERVER_START=f'touch {out / "server.start"}')
    for name in ['server.stop', 'server.start']:
        (out / name).unlink(missing_ok=True)
    (out / 'report.json').unlink(missing_ok=True)
    digest = hashlib.sha256(host.read_bytes()).hexdigest()
    for name in ['restart.request', 'restart.done']:
        (out / name).unlink(missing_ok=True)
    with (out / 'host.log').open('w') as log:
        process = subprocess.Popen([str(host)], env=env, stdout=log, stderr=log)
        try:
            # The limit counts from the host's last sign of progress, so a run slowed by machine load finishes and a hung one fails.
            quiet_limit, last_seen, last_progress, next_look = 120, None, time.time(), 0.0
            while process.poll() is None:
                now = time.time()
                if now >= next_look:
                    next_look = now + 1
                    seen = progress(log.name)
                    if seen != last_seen:
                        last_seen, last_progress = seen, now
                    elif now - last_progress > quiet_limit:
                        process.kill()
                        raise TimeoutError(f'client check made no progress for {quiet_limit} s; last written: {seen[1]}')
                request = out / 'restart.request'
                if request.exists():
                    down_for = float(request.read_text())
                    request.unlink()
                    info['restarted_daemon_pid'] = info['restart'](down_for)
                    (out / 'restart.done').write_text(str(info['restarted_daemon_pid']))
                time.sleep(0.05)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            if process.returncode:
                # The fixture's folder goes when this block ends; a failure or a timeout keeps wheeld's and the plugins' logs.
                kept = out / 'fixture-logs'
                shutil.rmtree(kept, ignore_errors=True)
                kept.mkdir(parents=True)
                if (info['root'] / 'logs').is_dir():
                    shutil.copytree(info['root'] / 'logs', kept, dirs_exist_ok=True)
                if (info['root'] / 'daemon.log').exists():
                    shutil.copy2(info['root'] / 'daemon.log', kept)
        if process.returncode:
            raise subprocess.CalledProcessError(process.returncode, str(host))
    report = json.loads((out / 'report.json').read_text())
    assert hashlib.sha256(host.read_bytes()).hexdigest() == digest
    bundled = bundled_server()
    app_info = app_bundle()
    report.update(daemon_pid=info['daemon_pid'], panes=info['panes'], saved_tree_after=info['saved_tree'](),
                  daemon_alive_after_client_exit=info['daemon_alive'](), host_sha256=digest, bundled_server=bundled, app_bundle=app_info)
    # Every conversation the stand-in Claude kept is in the fixture's own home, none in the person's
    # ~/.claude/projects: Claude Code names a project's folder by its path, every character outside
    # A-Za-z0-9 made '-', so the fixture's folder name appears in it.
    fixture_name = re.sub('[^A-Za-z0-9]', '-', info['root'].name)
    projects = pathlib.Path.home() / '.claude/projects'
    leaked = sorted(p.name for p in projects.iterdir() if fixture_name in p.name) if projects.is_dir() else []
    kept = sorted(p.name for p in (info['claude_home'] / 'projects').iterdir() if fixture_name in p.name)
    assert not leaked, f'check conversations reached {projects}: {leaked}'
    assert kept, f"the stand-in kept no conversation under {info['claude_home']}"
    report['claude_store'] = dict(home=str(info['claude_home']), kept=kept, leaked=leaked)
    (out / 'report.json').write_text(json.dumps(report, indent=2, ensure_ascii=False))
    print(json.dumps(dict(host_pid=report['host_pid'], daemon_pid=report['daemon_pid'], restarted_daemon_pid=info['restarted_daemon_pid'], restart=report['restart']['saw_down'], server_updated=report['server_updated'], space_drags=report['sessions_windows']['space_drags'], restore=report['sessions_windows']['restore'], server_lifecycle=report['server_lifecycle'], menu_bar={k: report['menu_bar'][k] for k in ('badge_before', 'fixture_waiting', 'rows_waiting', 'new_window', 'pairing', 'space_rows', 'server_line', 'dock_reopen', 'all_closed')}, bundled_server=report['bundled_server'], app_bundle=report['app_bundle'], layouts=report['layouts_received'],
                          ratio_saved=report['drag']['ratio_saved_by_wheeld'], resize_hold={k: report['drag'][k] for k in ('settled', 'window_resize')}, markdown=report['markdown'], attachments=report['composer']['attachments'], fork=dict(rows=report['conversations']['fork_rows']) | report['conversations']['fork'], recent=report['conversations']['recent'], reply_buttons=report['conversations']['reply_buttons'], message_menu={k: report['message_menu'][k] for k in ('items', 'copied_markdown', 'attached_draft_starts_with_quote')}, scroll=report['scroll'], popped_card=report['pane_grid']['popped_card'], tray=report['pane_grid']['tray'], card_drops=report['pane_grid']['card_drops'], zoom={k: report['pane_grid']['zoom'][k] for k in ('from', 'mid', 'zoomed', 'sent_grids', 'normal_ms', 'reduced')}, header=report['pane_grid']['header'], footer=report['footer'], status=report['status'], sidebar=report['sidebar'], title_row=report['title_row'], mirrors=report['mirrors'], web=report['web'], browser=report['browser'], commands=report['commands']['panes'], settings={k: report['settings'][k] for k in ['typed_saved', 'cli_write_seen', 'cleared_to', 'refusal']} | dict(chat=report['settings']['chat']['written'], project=report['settings']['project']['value'], builtins=len(report['settings']['builtins']), devices=report['settings']['devices']), claude_store=report['claude_store']), indent=2))
