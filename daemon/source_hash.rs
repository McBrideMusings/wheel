// The hash of wheeld's source, shared by `build.rs` (which bakes it in) and its test.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The local crates wheeld is compiled from, from the repo root: each one's `Cargo.toml`, `src/`
/// and `build.rs`. `tests/it/source_hash.rs` checks this file against what cargo read to build it.
const CRATES: [&str; 11] = [
    "charts",
    "chat",
    "clients/gpui/core",
    "clients/gpui/luau",
    "clients/gpui/plugin-view",
    "daemon",
    "diagrams",
    "proto",
    "sdk/rust",
    "tailnet",
    "workspace-hack",
];

/// The folders outside any `src/` whose files are compiled into wheeld.
const ASSETS: [&str; 3] = [
    "clients/gpui/vendor/inter",
    "daemon/mcp-logos",
    "daemon/plugins",
];

/// The single files it covers beside them.
const FILES: [&str; 6] = [
    "Cargo.toml",
    "Cargo.lock",
    "chat/icons/lucide.txt",
    "chat/icons/wheel.txt",
    "daemon/Info.plist.in",
    "daemon/source_hash.rs",
];

/// What lies in those folders and is not built into wheeld: other programs, tests and their
/// helpers. A change there must not ask anyone to restart the server.
const UNBUILT: [&str; 7] = [
    "charts/src/tests.rs",
    "chat/src/bin/",
    "chat/src/tests.rs",
    "clients/gpui/plugin-view/src/shot.rs",
    "clients/gpui/plugin-view/src/testdata/",
    "daemon/src/bin/",
    "daemon/src/test_support.rs",
];

/// The folders and the single files the hash covers under `repo`; `build.rs` watches the same.
fn inputs(repo: &Path) -> (Vec<String>, Vec<String>) {
    let mut trees: Vec<String> = ASSETS.map(String::from).to_vec();
    let mut files: Vec<String> = FILES.map(String::from).to_vec();
    for dir in CRATES {
        trees.push(format!("{dir}/src"));
        files.push(format!("{dir}/Cargo.toml"));
        let script = format!("{dir}/build.rs");
        if repo.join(&script).is_file() {
            files.push(script);
        }
    }
    (trees, files)
}

/// Every file the hash covers under `repo`, but for the built-ins, as (path from the root,
/// absolute path).
fn sources(repo: &Path) -> Vec<(String, PathBuf)> {
    let (trees, files) = inputs(repo);
    let mut sources = Vec::new();
    for tree in trees {
        let dir = repo.join(&tree);
        let mut found = Vec::new();
        walk(&dir, &dir, &mut found);
        sources.extend(
            found
                .into_iter()
                .map(|(rel, abs)| (format!("{tree}/{rel}"), abs))
                .filter(|(name, _)| !UNBUILT.iter().any(|u| name.starts_with(u))),
        );
    }
    sources.extend(files.into_iter().map(|name| {
        let path = repo.join(&name);
        (name, path)
    }));
    sources
}

/// 16 hex digits of SHA-256 over `sources(repo)` and `extra`, each file as its path from the repo
/// root and its bytes.
fn source_hash(repo: &Path, extra: Vec<(String, PathBuf)>) -> String {
    let mut sources = sources(repo);
    sources.extend(extra);
    sources.sort();
    let mut hash = Sha256::new();
    for (name, file) in &sources {
        let bytes = std::fs::read(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    hex[..16].to_string()
}

/// Every file under `dir`, as its path relative to `base` with `/` between parts, and its absolute path.
fn walk(base: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        // Links are not followed: what a built-in carries is what its folder holds.
        let kind = entry.file_type().unwrap();
        // Hidden files are the machine's litter; a hidden folder can be compiled in.
        if !kind.is_dir() && entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if kind.is_symlink() {
            panic!("{} is a link; the build reads only files", path.display());
        }
        if kind.is_dir() {
            walk(base, &path, files);
        } else {
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            files.push((rel, path.canonicalize().unwrap()));
        }
    }
}
