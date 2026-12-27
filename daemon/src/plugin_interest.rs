//! Which file events under the watched plugin folders can change what a plugin shows. It mirrors
//! what [`crate::plugins`] reads: a package's manifest, its scripts and modules, the files a page's
//! `watch` names, and, for a package that previews links, the files its backend's `watch` names.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::plugins::{
    glob_match, page_patterns, page_skipped, pattern_start, scan, skipped_folder, Package, MANIFEST,
    MODULE_DEPTH, MODULE_ENTRIES,
};
use wheel_proto::PluginScope;

#[derive(Debug, Default)]
pub(crate) struct Interest {
    /// The inode of each watched folder, each folder above one and each entry of a plugin folder;
    /// none for one that does not exist.
    known: HashMap<PathBuf, Option<u64>>,
    plugin_folders: Vec<PathBuf>,
    /// Each package folder, by its real path.
    packages: HashMap<PathBuf, Reads>,
}

/// What is read of one package besides its manifest; paths are relative to its folder.
#[derive(Debug, Default)]
struct Reads {
    /// Scripts, and the targets of symlinks a reader follows.
    files: Vec<PathBuf>,
    /// A pane or view runs a script, which loads every `.luau` file of the package.
    modules: bool,
    pages: Vec<String>,
    backend: Vec<String>,
}

impl Interest {
    /// The interest in `plugin_folders` and the `linked` packages their links point to. `wanted`
    /// holds both, all real paths.
    pub(crate) fn read(plugin_folders: Vec<PathBuf>, wanted: Vec<PathBuf>) -> Interest {
        let mut packages = HashMap::new();
        for folder in &plugin_folders {
            // A folder with no manifest yet is a package too: the manifest is what it waits for.
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if let Ok(root) = entry.path().canonicalize() {
                    if root.is_dir() {
                        packages.insert(root, Reads::default());
                    }
                }
            }
            for package in scan(folder, PluginScope::Machine) {
                if let Some(root) = package.dir().and_then(|d| d.canonicalize().ok()) {
                    let reads = Reads::of(&package, &root);
                    packages.insert(root, reads);
                }
            }
        }
        let entries = plugin_folders.iter().flat_map(|f| std::fs::read_dir(f).into_iter().flatten().flatten());
        let known = wanted
            .iter()
            .flat_map(|w| w.ancestors().map(Path::to_path_buf))
            .chain(entries.map(|e| e.path()))
            .map(|p| {
                let inode = inode(&p);
                (p, inode)
            })
            .collect();
        Interest { known, plugin_folders, packages }
    }

    /// Whether `path` is a watched folder, one above it or a package's entry.
    pub(crate) fn covers(&self, path: &Path) -> bool {
        self.known.contains_key(path)
    }

    /// Whether a change to `path` can change what a plugin shows.
    pub(crate) fn relevant(&self, path: &Path) -> bool {
        // The system reports a folder for anything added to it, which its own event covers. The
        // folder matters when it appeared, vanished or was replaced.
        if let Some(had) = self.known.get(path) {
            return inode(path) != *had;
        }
        // A package or link that is new.
        if self.plugin_folders.iter().any(|f| path.parent() == Some(f)) {
            return true;
        }
        path.ancestors().any(|root| {
            let Some(reads) = self.packages.get(root) else { return false };
            path.strip_prefix(root).is_ok_and(|rel| reads.may_read(root, rel))
        })
    }
}

fn inode(path: &Path) -> Option<u64> {
    std::fs::symlink_metadata(path).ok().map(|m| m.ino())
}

/// `path` without `.` components.
fn plain(path: &str) -> PathBuf {
    Path::new(path).components().filter(|c| matches!(c, Component::Normal(_))).collect()
}

impl Reads {
    fn of(package: &Package, root: &Path) -> Reads {
        let info = &package.info;
        let mut reads = Reads::default();
        let scripts = info
            .panes
            .iter()
            .filter(|p| p.page.is_none())
            .map(|p| p.script.as_str())
            .chain(info.views.iter().map(|v| v.script.as_str()));
        for script in scripts {
            reads.modules = true;
            reads.files.push(plain(script));
        }
        reads.pages = info.panes.iter().flat_map(|p| page_patterns(package, p)).collect();
        // A backend's answers are cached as link cards, which a change to its code drops.
        if !info.links.is_empty() {
            reads.backend = info.backend.iter().flat_map(|b| b.watch.clone()).collect();
        }

        // A symlink is read where it points, and events name that place.
        let target = |rel: &Path| {
            let real = root.join(rel).canonicalize().ok()?;
            let real = real.strip_prefix(root).ok()?.to_path_buf();
            (real != rel).then_some(real)
        };
        let linked_scripts: Vec<PathBuf> = reads.files.iter().filter_map(|f| target(f)).collect();
        reads.files.extend(linked_scripts);
        let linked_pages: Vec<String> = reads
            .pages
            .iter()
            .filter_map(|pattern| {
                let start = pattern_start(pattern);
                let real = target(Path::new(start)).filter(|_| !start.is_empty())?;
                Some(format!("{}{}", real.to_str()?, &pattern[start.len()..]))
            })
            .collect();
        reads.pages.extend(linked_pages);
        if reads.modules || !reads.pages.is_empty() {
            let mut left = MODULE_ENTRIES;
            linked_files(root, root, 0, &mut left, &mut reads.files);
        }
        reads
    }

    fn may_read(&self, root: &Path, rel: &Path) -> bool {
        // The package folder, its manifest, a script, or a folder on the way to one.
        if rel.as_os_str().is_empty() || rel == Path::new(MANIFEST) || self.files.iter().any(|f| f.starts_with(rel)) {
            return true;
        }
        let Some(name) = rel.to_str() else { return true };
        // A link to a folder is one, and a path that is gone may have been one.
        let folder = std::fs::metadata(root.join(rel)).map_or(true, |m| m.is_dir());
        // The folders a reader has to enter to get to what changed.
        let entered = if folder { Some(rel) } else { rel.parent() };
        let enters = |from: &str, skipped: fn(&str) -> bool| {
            entered.is_some_and(|dirs| {
                let dirs = dirs.strip_prefix(from).unwrap_or(dirs);
                !dirs.iter().any(|c| c.to_str().is_some_and(skipped))
            })
        };
        let module = self.modules
            && (folder || name.ends_with(".luau"))
            && enters("", skipped_folder);
        let matches = |pattern: &str| {
            if !folder {
                return glob_match(pattern, name);
            }
            // Whether the pattern can name a file below this folder: `*` also matches `/`.
            let below = format!("{name}/");
            let fixed = pattern.split('*').next().unwrap_or_default();
            fixed.starts_with(&below) || (pattern.contains('*') && below.starts_with(fixed))
        };
        module
            || self.pages.iter().any(|p| {
                let start = pattern_start(p);
                // A folder on the way to where the pattern starts, then what a page's walk enters.
                (folder && Path::new(start).starts_with(rel)) || (matches(p) && enters(start, page_skipped))
            })
            || self.backend.iter().any(|p| {
                let p = p.trim_start_matches("./");
                matches(p) && (!folder || enters("", page_skipped))
            })
    }
}

/// The files of the package that symlinks under `dir` point to.
fn linked_files(root: &Path, dir: &Path, depth: usize, left: &mut usize, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_symlink() {
            let Ok(real) = entry.path().canonicalize() else { continue };
            if let Ok(rel) = real.strip_prefix(root) {
                if real.is_file() {
                    found.push(rel.to_path_buf());
                }
            }
        } else if kind.is_dir() && depth < MODULE_DEPTH && !entry.file_name().to_str().is_some_and(page_skipped) {
            linked_files(root, &entry.path(), depth + 1, left, found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "[plugin]\nid = \"p\"\nversion = \"1\"\n";

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn fresh(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("wheel-interest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root.canonicalize().unwrap()
    }

    fn check(interest: &Interest, root: &Path, yes: &[&str], no: &[&str]) {
        for rel in yes {
            assert!(interest.relevant(&root.join(rel)), "{rel} must cause a re-read");
        }
        for rel in no {
            assert!(!interest.relevant(&root.join(rel)), "{rel} must cause no re-read");
        }
    }

    fn interest(folder: &Path) -> Interest {
        Interest::read(vec![folder.to_path_buf()], vec![folder.to_path_buf()])
    }

    #[test]
    fn a_script_package_reads_its_manifest_scripts_and_modules() {
        let folder = fresh("script");
        let p = folder.join("p");
        write(&p.join(MANIFEST), &format!("{HEAD}[[pane]]\nid = \"a\"\ntitle = \"A\"\nscript = \"./main.luau\"\n"));
        for file in ["main.luau", "lib/util.luau", "src/main.rs", "backend.log", "target/x.luau", "node_modules/y/y.luau", ".git/index", "gen/real.luau"] {
            write(&p.join(file), "x");
        }
        std::os::unix::fs::symlink("target/x.luau", p.join("linked.luau")).unwrap();
        check(
            &interest(&folder),
            &folder,
            &["p/wheel-plugin.toml", "p/main.luau", "p/lib/util.luau", "p/lib", "p/removed", "p/new.luau", "p/target/x.luau", "p/target", "q"],
            &["", "p", "p/src/main.rs", "p/backend.log", "p/target/debug/gone", "p/node_modules/y/y.luau", "p/.git/index", "p/dist/gone"],
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_page_package_reads_what_its_watch_names() {
        let folder = fresh("page");
        let p = folder.join("p");
        write(&p.join(MANIFEST), &format!("{HEAD}[[pane]]\nid = \"a\"\ntitle = \"A\"\npage = \"web/index.html\"\nwatch = [\"web/*\", \"dist/*.js\"]\n"));
        for file in ["web/index.html", "src/main.rs", "dist/app.js", "dist/app.css", "out/data.js", "web/node_modules/z.js"] {
            write(&p.join(file), "x");
        }
        std::os::unix::fs::symlink("../out/data.js", p.join("web/data.js")).unwrap();
        check(
            &interest(&folder),
            &folder,
            &["p/web/index.html", "p/web", "p/dist", "p/dist/app.js", "p/out/data.js"],
            &["p/dist/app.css", "p/src/main.rs", "p/src", "p/src/gone", "p/web/node_modules/z.js", "p/target/web/gone", "p/x.luau"],
        );
        // A page folder that is a link is read where it points.
        std::fs::remove_dir_all(p.join("web")).unwrap();
        std::fs::remove_dir_all(p.join("dist")).unwrap();
        write(&p.join("build/index.html"), "x");
        std::os::unix::fs::symlink("build", p.join("web")).unwrap();
        check(&interest(&folder), &folder, &["p/web", "p/build/index.html"], &["p/src/main.rs"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_folder_with_no_manifest_waits_for_one_and_a_linked_package_is_read_where_it_is() {
        let root = fresh("linked");
        let (folder, away) = (root.join("plugins"), root.join("away"));
        write(&away.join(MANIFEST), &format!("{HEAD}[[pane]]\nid = \"a\"\ntitle = \"A\"\nscript = \"main.luau\"\n"));
        std::fs::create_dir_all(folder.join("empty")).unwrap();
        std::os::unix::fs::symlink(&away, folder.join("p")).unwrap();
        let interest = Interest::read(vec![folder.clone()], vec![folder.clone(), away.clone()]);
        check(
            &interest,
            &root,
            &["away/main.luau", "plugins/empty/wheel-plugin.toml", "plugins/new"],
            &["away", "plugins", "plugins/p", "away/target/debug/x.luau", "plugins/empty/notes.txt", "elsewhere"],
        );
        // The package replaced by another folder, its link repointed, and one that vanished.
        std::fs::rename(&away, root.join("old")).unwrap();
        check(&interest, &root, &["away"], &[]);
        std::fs::create_dir_all(&away).unwrap();
        std::fs::remove_file(folder.join("p")).unwrap();
        std::os::unix::fs::symlink(root.join("old"), folder.join("p")).unwrap();
        std::fs::remove_dir_all(folder.join("empty")).unwrap();
        check(&interest, &root, &["away", "plugins/p", "plugins/empty"], &["plugins"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
