#!/usr/bin/env python3
"""Stage this Mac's machine plugins for the Linux host (ADR-0058's second deploy target).

    wheeld --list-plugins ~/.wheel/plugins | linux-plugins.py <staging-dir> <rust-target> <build-log>

Every machine plugin the listing names that lies in a git checkout (its folder, or a link to one) is staged
as a copy of its checkout's shape: <staging-dir>/<repo>/<the package's git-tracked files>, plus
each binary its `[backend] command` names, built for <rust-target> and put at the path the command
names, so the manifest runs unchanged on the host. A command naming `.../target/<profile>/<bin>`
is built with `cargo zigbuild` in the workspace that `target` belongs to; a package with its own
`build.sh` beside that `target` is built with `build.sh cross <rust-target>` instead, which leaves
its binaries under `target/<rust-target>/<profile>/`. A plugin outside any git checkout was installed
by its own tool, so it is named on stderr and left out.

Prints one JSON object: `links` maps each plugin id to its folder under <staging-dir>, and
`protect` lists the paths (rsync patterns, from each package's .gitignore) the host keeps when the
staged tree replaces its copy, so state a backend wrote there survives a deploy.
"""

import json
import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path


def git(top: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(top), *args], check=True, capture_output=True, text=True).stdout


def build(workspace: Path, profile: str, name: str, target: str, log) -> Path:
    if (workspace / "build.sh").is_file():
        cmd = ["bash", str(workspace / "build.sh"), "cross", target]
    else:
        cmd = ["cargo", "zigbuild", "--target", f"{target}.2.41", "--bin", name]
        if profile == "release":
            cmd.append("--release")
    print(f"building {name} ({profile}) in {workspace}: {' '.join(cmd)}", file=sys.stderr)
    if subprocess.run(cmd, cwd=workspace, stdout=log, stderr=log).returncode != 0:
        sys.exit(f"building {name} in {workspace} failed; see {log.name}")
    built = workspace / "target" / target / profile / name
    if not built.is_file():
        sys.exit(f"building {name} in {workspace} left no {built}")
    return built


def main() -> None:
    staging, target, log_path = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
    plugins = [p for p in json.load(sys.stdin) if p.get("scope") == "machine"]
    shutil.rmtree(staging, ignore_errors=True)
    staging.mkdir(parents=True)
    log = open(log_path, "w")
    links, protect = {}, []
    for plugin in plugins:
        folder = Path(plugin["dir"]).resolve()
        try:
            top = Path(git(folder, "rev-parse", "--show-toplevel").strip())
        except subprocess.CalledProcessError:
            print(f"left out {plugin['id']}: {folder} is in no git checkout", file=sys.stderr)
            continue
        # A manifest that does not load lists no backend, and the copy would delete the host's program.
        if plugin.get("error"):
            sys.exit(f"plugin {plugin['id']} does not load: {plugin['error']}")
        repo, rel = top.name, folder.relative_to(top)
        home = repo if rel == Path(".") else f"{repo}/{rel.as_posix()}"
        for f in git(top, "ls-files", "-z", "--", str(rel)).split("\0"):
            if f and (top / f).is_file():
                (staging / repo / f).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(top / f, staging / repo / f)
        backend = plugin.get("backend") or {}
        program = shlex.split(backend.get("command", ""))[:1]
        if program and not os.path.isabs(program[0]) and "target" in Path(program[0]).parts:
            binary = Path(os.path.normpath(folder / program[0]))
            parts = binary.relative_to(top).parts
            i = len(parts) - 1 - parts[::-1].index("target")
            profile, name = parts[i + 1], binary.name
            built = build(top.joinpath(*parts[:i]), profile, name, target, log)
            dest = staging / repo / binary.relative_to(top)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(built, dest)
        ignore = folder / ".gitignore"
        for line in ignore.read_text().splitlines() if ignore.is_file() else []:
            line = line.strip()
            if not line or line.startswith(("#", "!")):
                continue
            # As in gitignore, a pattern with no slash before its end matches at any depth.
            if "/" in line.rstrip("/"):
                protect.append(f"/{home}/{line.lstrip('/')}")
            else:
                protect += [f"/{home}/{line}", f"/{home}/**/{line}"]
        links[plugin["id"]] = home
    print(json.dumps({"links": links, "protect": protect}))


if __name__ == "__main__":
    main()
