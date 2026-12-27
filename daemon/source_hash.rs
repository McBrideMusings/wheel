// The hash of wheeld's source, shared by `build.rs` (which bakes it in) and its test.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The source folders the hash covers, from the repo root.
const TREES: [&str; 3] = ["daemon/src", "proto/src", "tailnet/src"];

/// The single files it covers beside them.
const FILES: [&str; 8] = [
    "daemon/Cargo.toml",
    "daemon/build.rs",
    "daemon/source_hash.rs",
    "daemon/Info.plist.in",
    "proto/Cargo.toml",
    "tailnet/Cargo.toml",
    "tailnet/build.rs",
    "Cargo.lock",
];

/// What lies in `TREES` and is not built into wheeld: the crate's other programs and its test
/// helpers. A change there must not ask anyone to restart the server.
const UNBUILT: [&str; 2] = ["daemon/src/bin/", "daemon/src/test_support.rs"];

/// 16 hex digits of SHA-256 over `TREES`, `FILES` and `extra` under the repo root `repo`, each
/// file as its path from the root and its bytes.
fn source_hash(repo: &Path, extra: Vec<(String, PathBuf)>) -> String {
    let mut sources = extra;
    for tree in TREES {
        let dir = repo.join(tree);
        let mut files = Vec::new();
        walk(&dir, &dir, &mut files);
        sources.extend(
            files
                .into_iter()
                .map(|(rel, abs)| (format!("{tree}/{rel}"), abs))
                .filter(|(name, _)| !UNBUILT.iter().any(|u| name.starts_with(u))),
        );
    }
    sources.extend(FILES.map(|name| (name.to_string(), repo.join(name))));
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
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        // Links are not followed: what a built-in carries is what its folder holds.
        let kind = entry.file_type().unwrap();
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
