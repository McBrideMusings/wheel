//! Which file events under the watched plugin folders can change what a plugin shows. It mirrors
//! what [`crate::plugins`] reads: a package's manifest, its scripts and modules, the files a page's
//! `watch` names, and, for a package that previews links, the files its backend's `watch` names.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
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
    /// Each package folder, by its real path, and each folder a page's linked folder points to.
    packages: HashMap<PathBuf, Reads>,
    /// Each link a reader follows and where it ends, existing or not.
    links: HashSet<PathBuf>,
}

/// What is read of one package besides its manifest; paths are relative to its folder.
#[derive(Debug, Default)]
struct Reads {
    /// Scripts.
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
        // Recorded before the packages are listed: a folder made in between then reads as new.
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
        let mut packages = HashMap::new();
        let mut links = HashSet::new();
        let mut elsewhere = Vec::new();
        for folder in &plugin_folders {
            // A folder with no manifest yet is a package too: the manifest is what it waits for.
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                follow(&entry.path().join(MANIFEST), &mut links);
                if let Ok(root) = entry.path().canonicalize() {
                    if root.is_dir() {
                        packages.insert(root, Reads::default());
                    }
                }
            }
            for package in scan(folder, PluginScope::Machine) {
                if let Some(root) = package.dir().and_then(|d| d.canonicalize().ok()) {
                    let reads = Reads::of(&package);
                    reads.follow_links(&root, &mut links, &mut elsewhere);
                    packages.insert(root, reads);
                }
            }
        }
        for (folder, pattern) in elsewhere {
            packages.entry(folder).or_insert_with(Reads::default).pages.push(pattern);
        }
        Interest { known, plugin_folders, packages, links }
    }

    /// Whether `path` is a watched folder, one above it or a package's entry.
    pub(crate) fn covers(&self, path: &Path) -> bool {
        self.known.contains_key(path)
    }

    /// Whether a change to `path` can change what a plugin shows.
    pub(crate) fn relevant(&self, path: &Path) -> bool {
        // A file a link ends at. A link itself is compared as any known entry is.
        if self.links.contains(path) && !path.is_symlink() {
            return true;
        }
        // The system reports a folder for anything added to it, which its own event covers. The
        // folder matters when it appeared, vanished or was replaced.
        if let Some(had) = self.known.get(path) {
            return inode(path) != *had;
        }
        // A package or link that is new.
        if self.plugin_folders.iter().any(|f| path.parent() == Some(f)) {
            return true;
        }
        // A folder on the way to where a link ends.
        if self.links.iter().any(|l| l.starts_with(path)) {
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
    fn of(package: &Package) -> Reads {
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

        reads
    }

    /// Adds to `links` what the links a reader of this package follows pass through, and to
    /// `elsewhere` each folder a page reads through a link, with the pattern below it.
    fn follow_links(&self, root: &Path, links: &mut HashSet<PathBuf>, elsewhere: &mut Vec<(PathBuf, String)>) {
        for script in &self.files {
            follow(&root.join(script), links);
        }
        let mut left = MODULE_ENTRIES;
        if self.modules {
            file_links(root, root, &|rel| rel.ends_with(".luau"), 0, &mut left, links);
        }
        for pattern in &self.pages {
            let start = pattern_start(pattern);
            let rest = pattern[start.len()..].trim_start_matches('/');
            let mut dir = root.join(start);
            if let Some(to) = follow(&dir, links).filter(|_| !start.is_empty()) {
                elsewhere.push((to.clone(), rest.to_string()));
                dir = to;
            }
            file_links(&dir, &dir, &|rel| glob_match(rest, rel), 0, &mut left, links);
        }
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

/// Where `path` ends once every link on it is followed, whether or not anything is there, adding
/// each link passed and that end to `links`; none for a path with no link.
fn follow(path: &Path, links: &mut HashSet<PathBuf>) -> Option<PathBuf> {
    let parts = |p: &Path| p.components().map(|c| c.as_os_str().to_owned()).collect::<Vec<OsString>>();
    let mut rest: VecDeque<OsString> = parts(path).into();
    let mut at = PathBuf::new();
    // As many links as the system follows before it gives up.
    let mut hops = 0;
    while let Some(part) = rest.pop_front() {
        if part == "." {
            continue;
        }
        if part == ".." {
            at.pop();
            continue;
        }
        at.push(part);
        let Ok(to) = std::fs::read_link(&at) else { continue };
        if hops == 40 {
            return None;
        }
        hops += 1;
        links.insert(at.clone());
        // An absolute target starts with `/`, which replaces `at` when pushed.
        at.pop();
        for part in parts(&to).into_iter().rev() {
            rest.push_front(part);
        }
    }
    (hops > 0).then(|| {
        links.insert(at.clone());
        at
    })
}

/// Follows each link under `dir` whose path below `base` a reader takes.
fn file_links(base: &Path, dir: &Path, takes: &dyn Fn(&str) -> bool, depth: usize, left: &mut usize, links: &mut HashSet<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_symlink() {
            if path.strip_prefix(base).ok().and_then(Path::to_str).is_some_and(takes) {
                follow(&path, links);
            }
        } else if kind.is_dir() && depth < MODULE_DEPTH && !entry.file_name().to_str().is_some_and(page_skipped) {
            file_links(base, &path, takes, depth + 1, left, links);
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

    fn link(target: &str, at: &Path) {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, at).unwrap();
    }

    #[test]
    fn a_page_file_linked_to_a_sibling_folder_is_read_there() {
        let folder = fresh("sibling");
        let p = folder.join("p");
        write(&p.join(MANIFEST), &format!("{HEAD}[[pane]]\nid = \"a\"\ntitle = \"A\"\npage = \"web/index.html\"\nwatch = [\"web/*\"]\n"));
        write(&folder.join("_common/app.js"), "x");
        link("../../_common/app.js", &p.join("web/app.js"));
        check(&interest(&folder), &folder, &["_common/app.js"], &["_common/other.js"]);
        // The folder itself linked outside the package.
        std::fs::remove_dir_all(p.join("web")).unwrap();
        link("../_common", &p.join("web"));
        check(&interest(&folder), &folder, &["_common/app.js", "_common/new.js"], &["p/src/main.rs"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_link_into_build_output_is_read_while_the_output_is_gone() {
        let folder = fresh("gone");
        let (script, page) = (folder.join("script"), folder.join("page"));
        write(&script.join(MANIFEST), &format!("{HEAD}[[pane]]\nid = \"a\"\ntitle = \"A\"\nscript = \"gen/main.luau\"\n"));
        link("../build/main.luau", &script.join("gen/main.luau"));
        link("build/extra.luau", &script.join("extra.luau"));
        let head = HEAD.replace("\"p\"", "\"q\"");
        write(&page.join(MANIFEST), &format!("{head}[[pane]]\nid = \"a\"\ntitle = \"A\"\npage = \"web/index.html\"\nwatch = [\"web/*\"]\n"));
        link("build/site", &page.join("web"));
        // Neither package's `build` exists: the state after a build's clean.
        check(
            &interest(&folder),
            &folder,
            &["script/build", "script/build/main.luau", "script/build/extra.luau", "page/build", "page/build/site", "page/build/site/index.html"],
            &["script/build/other.o", "page/build/other.o"],
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
