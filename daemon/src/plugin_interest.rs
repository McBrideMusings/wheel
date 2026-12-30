//! Which plugin packages a file event under the watched plugin folders touches: each one where the
//! event's path can change what [`crate::plugins`] reads of it, in its folder or where a link of it
//! ends.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::plugins::{
    glob_match, load, page_patterns, page_skipped, pattern_start, real_path, skipped_folder, MANIFEST, MODULE_DEPTH,
    MODULE_ENTRIES,
};
use wheel_proto::{PluginInfo, PluginScope};

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Interest {
    /// The inode of each watched folder, each folder above one and each entry of a plugin folder;
    /// none for one that does not exist.
    known: HashMap<PathBuf, Option<u64>>,
    plugin_folders: Vec<PathBuf>,
    /// Each link a plugin folder's entry goes through, and where it ends.
    entry_links: HashSet<PathBuf>,
    /// By the real path of each package folder, or of where it will be once it exists.
    packages: BTreeMap<PathBuf, Reads>,
}

/// What was last read of one package.
#[derive(Debug, Default, PartialEq)]
struct Reads {
    /// None with no manifest yet: the manifest is what the folder waits for.
    manifest: Option<PluginInfo>,
    /// Each link its manifest, a script, a module or a page's files go through, and where it ends.
    links: HashSet<PathBuf>,
    /// The paths below lower-cased, as macOS opens a path whatever its case: each pane's and
    /// view's script, the pages' and their backend's patterns with the folder each starts in, and the `[backend]
    /// watch` of a package that previews links.
    scripts: Vec<PathBuf>,
    patterns: Vec<(PathBuf, String)>,
    backend_watch: Vec<String>,
}

/// What events call for reading again.
#[derive(Debug, Default)]
pub(crate) struct Changed {
    /// Everything: a folder or a package appeared, vanished or was replaced.
    pub(crate) all: bool,
    /// Else these packages, by folder.
    pub(crate) packages: BTreeSet<PathBuf>,
}

impl Changed {
    pub(crate) fn all() -> Changed {
        Changed { all: true, ..Changed::default() }
    }

    pub(crate) fn is_empty(&self) -> bool {
        !self.all && self.packages.is_empty()
    }

    pub(crate) fn add(&mut self, other: Changed) {
        self.all |= other.all;
        self.packages.extend(other.packages);
    }
}

impl Interest {
    /// The interest in `plugin_folders` and the packages in them. `wanted` holds the folders and
    /// the linked packages, all real paths.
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
        let mut entry_links = HashSet::new();
        let mut packages = BTreeMap::new();
        for folder in &plugin_folders {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let root = follow(&entry.path(), &mut entry_links).unwrap_or_else(|| entry.path());
                let reads = Reads::of(&root);
                packages.insert(root, reads);
            }
        }
        Interest { known, plugin_folders, entry_links, packages }
    }

    /// What a change to `path` calls for reading again. A `rescan` says changes under `path` were
    /// dropped.
    pub(crate) fn touched(&self, path: &Path, rescan: bool) -> Changed {
        let known = self.known.get(path);
        let all = match known {
            // The system reports a folder for anything added to it, which its own event covers.
            // The folder matters here when it appeared, vanished or was replaced.
            Some(had) => inode(path) != *had,
            // A new entry of a plugin folder, or a change on the way to where one points.
            None => {
                self.plugin_folders.iter().any(|f| path.parent() == Some(f))
                    || self.entry_links.iter().any(|l| l.starts_with(path))
            }
        };
        if all || (rescan && (known.is_some() || self.packages.keys().any(|r| r.starts_with(path)))) {
            return Changed::all();
        }
        // None for a path that is gone, which may have been a file or a folder.
        let folder = std::fs::symlink_metadata(path).ok().map(|m| m.is_dir());
        let packages = self
            .packages
            .iter()
            .filter(|(root, reads)| {
                // A folder that was on the way to the package or a link of it.
                let above = known.is_none()
                    && std::iter::once(*root).chain(&reads.links).any(|r| r != path && r.starts_with(path));
                above || reads.changed_by(root, path, folder)
            })
            .map(|(root, _)| root.clone())
            .collect();
        Changed { all: false, packages }
    }

    /// Reads the package at `root` again, and returns its manifest. None when the manifest is not
    /// the one last read: what that changes takes a full read.
    pub(crate) fn reread(&mut self, root: &Path) -> Option<Option<PluginInfo>> {
        let had = self.packages.get_mut(root)?;
        let now = Reads::of(root);
        if now.manifest != had.manifest {
            return None;
        }
        let manifest = now.manifest.clone();
        *had = now;
        Some(manifest)
    }
}

/// Whether the walk that starts above `below` leaves it out. `folder` says its last name is one.
fn left_out(below: &Path, folder: bool, skipped: fn(&str) -> bool) -> bool {
    let folders = below.components().count().saturating_sub(usize::from(!folder));
    below.components().take(folders).any(|c| c.as_os_str().to_str().is_some_and(skipped))
}

fn inode(path: &Path) -> Option<u64> {
    std::fs::symlink_metadata(path).ok().map(|m| m.ino())
}

impl Reads {
    fn of(root: &Path) -> Reads {
        let mut reads = Reads::default();
        follow(&root.join(MANIFEST), &mut reads.links);
        let Some(package) = load(root.to_path_buf(), PluginScope::Machine) else { return reads };
        let lower = |path: &str| path.trim_start_matches("./").to_lowercase();
        let info = &package.info;
        let scripts: Vec<&str> = (info.panes.iter().map(|p| p.script.as_str()))
            .chain(info.views.iter().map(|v| v.script.as_str()))
            .filter(|s| !s.is_empty())
            .collect();
        for script in &scripts {
            follow(&root.join(script), &mut reads.links);
            reads.scripts.push(lower(script).into());
        }
        if !scripts.is_empty() {
            let mut left = MODULE_ENTRIES;
            file_links(root, 0, &mut left, skipped_folder, ".luau", &mut reads.links);
        }
        let mut patterns: BTreeSet<String> = info.panes.iter().flat_map(|p| page_patterns(&package, p)).collect();
        // A page is as old as the backend that serves it, which watches its files only once it ran.
        if info.panes.iter().any(|p| p.page.is_some()) {
            patterns.extend(info.backend.iter().flat_map(|b| b.watch.iter().cloned()));
        }
        for pattern in &patterns {
            // A link inside the package is covered by the package; one that leaves it is not.
            let dir = root.join(pattern_start(pattern));
            let dir = follow(&dir, &mut reads.links).unwrap_or(dir);
            let mut left = MODULE_ENTRIES;
            file_links(&dir, 0, &mut left, page_skipped, "", &mut reads.links);
            let pattern = lower(pattern);
            reads.patterns.push((pattern_start(&pattern).into(), pattern));
        }
        if let Some(backend) = info.backend.as_ref().filter(|_| !info.links.is_empty()) {
            reads.backend_watch = backend.watch.iter().map(|w| lower(w)).collect();
        }
        reads.manifest = Some(package.info);
        reads
    }

    /// Whether a change at `path` can change what is read of the package at `root`. `folder` says
    /// what is at `path` now, none for nothing.
    fn changed_by(&self, root: &Path, path: &Path, folder: Option<bool>) -> bool {
        let is_folder = folder == Some(true);
        // A link, its end, or below where one ends.
        let linked = self.links.iter().any(|l| {
            l.starts_with(path) || path.strip_prefix(l).is_ok_and(|below| !left_out(below, is_folder, page_skipped))
        });
        if linked {
            return true;
        }
        let Ok(below) = path.strip_prefix(root) else { return false };
        let lower = PathBuf::from(below.to_string_lossy().to_lowercase());
        // The package folder or a script, or a folder on the way to one or to a page's files.
        let mut named = self.scripts.iter().chain(self.patterns.iter().map(|(start, _)| start));
        if below.as_os_str().is_empty() || named.any(|n| n.starts_with(&lower)) {
            return true;
        }
        let walked = !left_out(below, is_folder, page_skipped)
            || self.patterns.iter().any(|(start, _)| {
                lower.strip_prefix(start).is_ok_and(|rest| !left_out(rest, is_folder, page_skipped))
            });
        if !walked {
            return false;
        }
        // A folder, or a path that is gone, can hold or have held anything.
        let name = lower.to_string_lossy();
        folder != Some(false)
            || name == MANIFEST
            || name.ends_with(".luau")
            || self.patterns.iter().any(|(_, pattern)| glob_match(pattern, &name))
            || self.backend_watch.iter().any(|w| glob_match(w, &name))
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
        // Named as on disk, as an event names it: a link's text can differ in case.
        let end = real_path(&at);
        links.insert(end.clone());
        end
    })
}

/// Follows each link under `dir` whose name ends in `suffix`, in the folders not `skipped`.
fn file_links(
    dir: &Path,
    depth: usize,
    left: &mut usize,
    skipped: fn(&str) -> bool,
    suffix: &str,
    links: &mut HashSet<PathBuf>,
) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let Ok(kind) = entry.file_type() else { continue };
        let name = entry.file_name();
        let name = name.to_str();
        if kind.is_symlink() {
            if name.is_some_and(|n| n.ends_with(suffix)) {
                follow(&entry.path(), links);
            }
        } else if kind.is_dir() && depth < MODULE_DEPTH && !name.is_some_and(skipped) {
            file_links(&entry.path(), depth + 1, left, skipped, suffix, links);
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

    fn link(target: &str, at: &Path) {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, at).unwrap();
    }

    fn page(folder: &Path, name: &str, page: &str, watch: &str) {
        let head = HEAD.replace("\"p\"", &format!("\"{name}\""));
        let pane = format!("[[pane]]\nid = \"a\"\ntitle = \"A\"\npage = \"{page}\"\nwatch = [{watch}]\n");
        write(&folder.join(name).join(MANIFEST), &format!("{head}{pane}"));
    }

    fn interest(folder: &Path) -> Interest {
        Interest::read(vec![folder.to_path_buf()], vec![folder.to_path_buf()])
    }

    /// Each path below `root` with what it calls for: `*` for everything, else the names of the
    /// package folders read again.
    fn check(interest: &Interest, root: &Path, cases: &[(&str, &str)]) {
        for (rel, want) in cases {
            let changed = interest.touched(&root.join(rel), false);
            let names: Vec<_> = changed.packages.iter().map(|p| p.file_name().unwrap().to_string_lossy()).collect();
            let got = if changed.all { "*".to_string() } else { names.join(" ") };
            assert_eq!(got, *want, "{rel}");
        }
    }

    #[test]
    fn a_change_reads_a_package_only_when_it_can_change_what_is_read_of_it() {
        let folder = fresh("inside");
        page(&folder, "p", "web/index.html", "\"web/*\"");
        page(&folder, "q", "index.html", "\"index.html\", \"app.js\"");
        write(&folder.join("p/web/index.html"), "x");
        write(&folder.join("q/app.js"), "x");
        for unread in ["p/target/debug/a.o", "p/node_modules/y/y.js", "p/.git/index", "p/backend.log", "p/target/x.luau"] {
            write(&folder.join(unread), "x");
        }
        let outer = folder.parent().unwrap();
        let interest = interest(&folder);
        check(&interest, &folder, &[
            ("p/target/debug/a.o", ""),
            ("p/target/debug/gone.o", ""),
            ("p/target/x.luau", ""),
            ("p/target", ""),
            ("p/node_modules/y/y.js", ""),
            ("p/.git/index", ""),
            ("p/backend.log", ""),
            // Gone, so it may have been anything.
            ("p/old.log", "p"),
            ("p/web/app.js", "p"),
            ("p", "p"),
            ("q/app.js", "q"),
            ("p/wheel-plugin.toml", "p"),
            ("new", "*"),
        ]);
        check(&interest, outer, &[("elsewhere/a", "")]);
        // An exactly named file that is gone.
        std::fs::remove_file(folder.join("q/app.js")).unwrap();
        check(&interest, &folder, &[("q/app.js", "q")]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_is_read_below_a_skipped_folder_still_reads_the_package() {
        let folder = fresh("below-skipped");
        page(&folder, "page", "target/site/index.html", "\"target/site/*\"");
        write(&folder.join("page/target/site/index.html"), "x");
        write(&folder.join("page/target/other.html"), "x");
        check(&interest(&folder), &folder, &[
            ("page/target/site/index.html", "page"),
            ("page/target/site/gone.js", "page"),
            ("page/target", "page"),
            ("page/target/other.html", ""),
        ]);
        let script = |name: &str, script: &str| {
            let manifest = format!("{}[[pane]]\nid = \"a\"\ntitle = \"A\"\nscript = \"{script}\"\n", HEAD.replace("\"p\"", &format!("\"{name}\"")));
            write(&folder.join(name).join(MANIFEST), &manifest);
        };
        script("script", "target/Main.luau");
        write(&folder.join("script/target/main.luau"), "x");
        write(&folder.join("script/target/u.luau"), "x");
        check(&interest(&folder), &folder, &[("script/target/main.luau", "script"), ("script/target/u.luau", "")]);
        script("linked", "main.luau");
        write(&folder.join("linked/target/gen.luau"), "x");
        write(&folder.join("linked/target/mod.luau"), "x");
        write(&folder.join("linked/target/unused.o"), "x");
        link("target/gen.luau", &folder.join("linked/main.luau"));
        link("../target/mod.luau", &folder.join("linked/lib/mod.luau"));
        check(&interest(&folder), &folder, &[
            ("linked/target/gen.luau", "linked"),
            ("linked/target/mod.luau", "linked"),
            ("linked/target/unused.o", ""),
        ]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_change_in_a_linked_folder_of_a_page_reads_the_package() {
        let folder = fresh("linked-folder");
        page(&folder, "p", "web/index.html", "\"web/*\"");
        write(&folder.join("p/build/assets/a.js"), "x");
        link("../build/assets", &folder.join("p/web/assets"));
        write(&folder.join("_common/assets/a.js"), "x");
        link("../../_common/assets", &folder.join("p/web/shared"));
        check(&interest(&folder), &folder, &[("p/build/assets/b.js", "p"), ("_common/assets/b.js", "_common p")]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// macOS opens a path whatever its case, and an event names it as it is on disk.
    #[test]
    fn a_path_written_in_another_case_is_compared_as_it_is_on_disk() {
        let folder = fresh("case");
        page(&folder, "p", "Web/index.html", "\"Web/*\"");
        write(&folder.join("p/web/index.html"), "x");
        write(&folder.join("_common/app.js"), "x");
        link("../../_COMMON/app.js", &folder.join("p/web/app.js"));
        // On a case-sensitive disk the link dangles and names nothing else.
        let folded = folder.join("_COMMON").exists();
        let common = if folded { "p" } else { "" };
        check(&interest(&folder), &folder, &[("p/web/other.js", "p"), ("_common/app.js", common)]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_page_file_linked_to_a_sibling_folder_is_read_there() {
        let folder = fresh("sibling");
        page(&folder, "p", "web/index.html", "\"web/*\"");
        write(&folder.join("_common/app.js"), "x");
        link("../../_common/app.js", &folder.join("p/web/app.js"));
        // `_common` has no manifest, so no file in it concerns it as a package of its own.
        write(&folder.join("_common/other.js"), "x");
        check(&interest(&folder), &folder, &[("_common/app.js", "p"), ("_common/other.js", "")]);
        // The folder itself linked outside the package.
        std::fs::remove_dir_all(folder.join("p/web")).unwrap();
        link("../_common", &folder.join("p/web"));
        check(&interest(&folder), &folder, &[("_common/new.js", "_common p")]);
        // And gone, as a build's clean leaves it.
        std::fs::remove_dir_all(folder.join("_common")).unwrap();
        check(&interest(&folder), &folder, &[("_common", "*")]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_folder_with_no_manifest_waits_for_one_and_a_linked_package_is_read_where_it_is() {
        let root = fresh("linked");
        let (folder, away) = (root.join("plugins"), root.join("away"));
        write(&away.join(MANIFEST), HEAD);
        std::fs::create_dir_all(folder.join("empty")).unwrap();
        std::os::unix::fs::symlink(&away, folder.join("p")).unwrap();
        link("../later/q", &folder.join("q"));
        let mut interest = Interest::read(vec![folder.clone()], vec![folder.clone(), away.clone()]);
        check(&interest, &root, &[
            ("away/target/debug/x", ""),
            ("plugins/empty/wheel-plugin.toml", "empty"),
            ("plugins/new", "*"),
            ("later", "*"),
            ("away", "away"),
            ("plugins", ""),
            ("plugins/p", ""),
            ("elsewhere", ""),
        ]);
        // A manifest that is as it was, one that appeared and one that changed.
        assert!(interest.reread(&away).is_some_and(|m| m.is_some()));
        assert_eq!(interest.reread(&folder.join("empty")), Some(None));
        write(&folder.join("empty").join(MANIFEST), HEAD);
        assert_eq!(interest.reread(&folder.join("empty")), None);
        write(&away.join(MANIFEST), &HEAD.replace("\"1\"", "\"2\""));
        assert_eq!(interest.reread(&away), None);
        // The package replaced by another folder, and its link repointed.
        std::fs::rename(&away, root.join("old")).unwrap();
        check(&interest, &root, &[("away", "*")]);
        std::fs::create_dir_all(&away).unwrap();
        std::fs::remove_file(folder.join("p")).unwrap();
        std::os::unix::fs::symlink(root.join("old"), folder.join("p")).unwrap();
        check(&interest, &root, &[("away", "*"), ("plugins/p", "*")]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
