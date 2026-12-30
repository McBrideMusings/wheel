#!/usr/bin/env python3
"""Build the client: the Rust binaries, the bundled server, and the app bundle.

    build.py [release|dev] [--check]

`release` (the default) makes `target/app/Wheel.app`, id `com.piercemakes.wheel`, carrying the
release wheeld as `com.piercemakes.wheel.daemon` on 7420. `dev` makes `target/app/Wheel Dev.app`, id
`com.piercemakes.wheel.dev`, with the DEV icon and the debug wheeld as
`com.piercemakes.wheel.dev.daemon` on 7422. These are the ids macOS holds the permissions and login
items under, so `make deploy-client` and `make deploy-dev` install these bundles as
`/Applications/Wheel.app` and `/Applications/Wheel Dev.app` (ADR-0040).

The app links no Swift and no Xcode build runs. `check_no_swift` fails the build if `wheel-gpui`
carries a Swift symbol (mangled `$s`) or one of libghostty's surface or app API, or loads the Swift
runtime; GPUI's own Rust Luau and ghostty-vt are expected. CARGO_TARGET_DIR is honoured for the
client's own crates.

The server goes in through `tools/embed-wheeld.sh` (CONFIGURATION Release or Debug picks the variant):
it builds the repo's wheeld, `wheel` and `wheel-commands` (into the repo's own target directory) and
puts `Contents/Helpers/<server name>.wheelserver`, `Helpers/wheel`, `Helpers/wheel-commands`,
`Resources/wheel-server.sh` and `Resources/WheelDaemon.plist` in the bundle (CLAUDE.md,
"Deploying Wheel from inside Wheel").

Every binary and the bundle are signed with the keychain's Apple Development certificate
(`tools/signing-identity`), so macOS keeps the permissions it
granted across rebuilds; with no certificate the signature is ad hoc.

`--check` also builds the hidden regression check, `wheel-gpui-check`, and makes
`target/app/check/<name>.app`: a copy of the bundle with the check beside `Wheel`, signed again.
The check runs from inside a bundle because it finds the server through its own path; the bundle that is installed never carries it.
"""
import os, pathlib, plistlib, re, shutil, subprocess, sys, tempfile

# Any Swift symbol (each starts `$s`, `_$s` in nm) and libghostty's surface and app API; GPUI's own Rust Luau (lua_) and ghostty-vt stay.
FORBIDDEN = re.compile(r'\s_?\$s|ghostty_surface_|ghostty_app_')
def forbidden_symbols(nm_output):
    return [line for line in nm_output.splitlines() if FORBIDDEN.search(line)]
def swift_libraries(otool_output):
    # otool -L's first line names the binary itself.
    return [line.strip() for line in otool_output.splitlines()[1:] if 'libswift' in line]
def check_no_swift(binary):
    found = forbidden_symbols(subprocess.run(['nm', str(binary)], check=True, capture_output=True, text=True).stdout)
    if found:
        sys.exit(f'{binary} carries {len(found)} Swift or Swift Ghostty symbols, e.g. {found[0].strip()}')
    libraries = swift_libraries(subprocess.run(['otool', '-L', str(binary)], check=True, capture_output=True, text=True).stdout)
    if libraries:
        sys.exit(f'{binary} loads the Swift runtime: {libraries[0]}')
assert forbidden_symbols('0000 T _wheel_native_attach\n0000 T _$s8WheelKit8KeyChordV\n                 U _$sSSN') == ['0000 T _$s8WheelKit8KeyChordV', '                 U _$sSSN']
assert not forbidden_symbols('0000 T _lua_pushnil\n0000 T _ghostty_terminal_new\n0000 T __ZN4core3fmt5write17h$u7b$E')
assert swift_libraries('x:\n\t/usr/lib/swift/libswiftCore.dylib (compatibility version 1.0.0)\n\t/usr/lib/libSystem.B.dylib') == ['/usr/lib/swift/libswiftCore.dylib (compatibility version 1.0.0)']

VARIANTS = dict(
    release=dict(name='Wheel', bundle_id='com.piercemakes.wheel', configuration='Release', icon='AppIcon'),
    dev=dict(name='Wheel Dev', bundle_id='com.piercemakes.wheel.dev', configuration='Debug', icon='AppIconDev'),
)
args = sys.argv[1:]
with_check = '--check' in args
args = [a for a in args if a != '--check']
variant = args[0] if args else 'release'
if variant not in VARIANTS or len(args) > 1:
    sys.exit('usage: build.py [release|dev] [--check]')
spec = VARIANTS[variant]

here = pathlib.Path(__file__).resolve().parent
client = here.parent
repo = client.parents[1]
target = pathlib.Path(os.environ.get('CARGO_TARGET_DIR', client / 'target'))
bundle = client / 'target/app' / f"{spec['name']}.app"
contents = bundle / 'Contents'
# The bundle holds only what this build puts there.
shutil.rmtree(bundle, ignore_errors=True)
(contents / 'MacOS').mkdir(parents=True)
(contents / 'Resources').mkdir()
identity = subprocess.run([str(repo / 'tools/signing-identity')], check=True, capture_output=True, text=True).stdout.strip() or '-'
if identity == '-':
    print('warning: no Apple Development certificate in the keychain; signing ad hoc', file=sys.stderr)

packages = ['-p', 'wheel-gpui'] + (['-p', 'wheel-gpui-check'] if with_check else [])
subprocess.run(['cargo', '+stable', 'build', '--release', *packages, '--manifest-path', str(client / 'Cargo.toml')], check=True)
# A binary written over one macOS has already run is killed at its next launch ("load code
# signature error 2": the mapped pages no longer match the signature), so each is replaced, never
# overwritten, and signed again.
def fresh(path):
    path.unlink(missing_ok=True)
    return path
def sign(path):
    # codesign reports "replacing existing signature" on stderr for every rebuild; only a failure is shown.
    signed = subprocess.run(['codesign', '--force', '--sign', identity, str(path)], capture_output=True, text=True)
    if signed.returncode:
        sys.exit(f'codesign of {path} failed: {signed.stderr.strip()}')
shutil.copy2(target / 'release/wheel-gpui', contents / 'MacOS/Wheel')
sign(contents / 'MacOS/Wheel')

# The icon is the asset set beside the client (the DEV band for the dev variant), folded into an .icns:
# the set's sizes are each iconset entry and its @2x.
iconset_src = client / 'Assets.xcassets' / f"{spec['icon']}.appiconset"
with tempfile.TemporaryDirectory() as tmp:
    iconset = pathlib.Path(tmp) / 'AppIcon.iconset'
    iconset.mkdir()
    for size in [16, 32, 128, 256, 512]:
        shutil.copy2(iconset_src / f'{size}.png', iconset / f'icon_{size}x{size}.png')
        shutil.copy2(iconset_src / f'{size * 2}.png', iconset / f'icon_{size}x{size}@2x.png')
    subprocess.run(['iconutil', '-c', 'icns', str(iconset), '-o', str(fresh(contents / 'Resources/AppIcon.icns'))], check=True)

# The Loki push address the app ships its log to, from the build environment or ~/.claude/.env as
# WHEEL_LOGSHIP_ENDPOINT; none leaves the key out, and the app ships nothing.
logship_endpoint = os.environ.get('WHEEL_LOGSHIP_ENDPOINT')
if logship_endpoint is None and (pathlib.Path.home() / '.claude/.env').is_file():
    logship_endpoint = subprocess.run(['bash', '-c', 'set -a; . "$HOME/.claude/.env"; printf %s "${WHEEL_LOGSHIP_ENDPOINT:-}"'],
                                      capture_output=True, text=True).stdout
logship = dict(LogShipEndpoint=logship_endpoint.strip()) if logship_endpoint and logship_endpoint.strip() else {}
(contents / 'Info.plist').write_bytes(plistlib.dumps(dict(
    CFBundleDevelopmentRegion='en', CFBundleExecutable='Wheel', CFBundleIdentifier=spec['bundle_id'],
    CFBundleName=spec['name'], CFBundleDisplayName=spec['name'], CFBundlePackageType='APPL',
    CFBundleInfoDictionaryVersion='6.0', CFBundleIconFile='AppIcon', CFBundleSupportedPlatforms=['MacOSX'],
    LSApplicationCategoryType='public.app-category.developer-tools', LSMinimumSystemVersion='15.0',
    NSHighResolutionCapable=True,
    NSMicrophoneUsageDescription='Wheel turns what you say into the text of a message, on this Mac. Your voice never leaves it.',
    # A browser pane opens whatever address it is given, plain http on a Tailscale or LAN host included.
    NSLocalNetworkUsageDescription='Wheel looks for other machines running Wheel on your network.', NSBonjourServices=['_wheel._tcp'],
    NSAppTransportSecurity=dict(NSAllowsArbitraryLoadsInWebContent=True), **logship)))
subprocess.run(['bash', str(client / 'tools/embed-wheeld.sh')], check=True, env=dict(os.environ,
    CONFIGURATION=spec['configuration'], CONTENTS=str(contents), SIGN_IDENTITY=identity))
# The bundle is signed last, after every file inside it is in place and signed.
sign(bundle)
check_no_swift(contents / 'MacOS/Wheel')
if with_check:
    checked = client / 'target/app/check' / bundle.name
    shutil.rmtree(checked, ignore_errors=True)
    checked.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(['ditto', str(bundle), str(checked)], check=True)
    shutil.copy2(target / 'release/wheel-gpui-check', checked / 'Contents/MacOS/wheel-gpui-check')
    sign(checked / 'Contents/MacOS/wheel-gpui-check')
    sign(checked)
print(bundle)
