//! Which plugin packages a file event under the watched plugin folders touches: each one the event
//! is inside, its folder or where a link of it ends. Nothing is decided from a file's name, so what
//! [`crate::plugins`] reads of a package cannot be missed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::plugins::{
    load, page_patterns, page_skipped, pattern_start, real_path, MANIFEST, MODULE_DEPTH, MODULE_ENTRIES,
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
    /// Each link its manifest or a page's files go through, and where it ends.
    links: HashSet<PathBuf>,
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
        let packages = self
            .packages
            .iter()
            .filter(|(root, reads)| {
                std::iter::once(*root)
                    .chain(&reads.links)
                    // Inside one, or a folder on the way to one.
                    .any(|r| path.starts_with(r) || (known.is_none() && r.starts_with(path)))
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
        had.links = now.links;
        Some(now.manifest)
    }
}

fn inode(path: &Path) -> Option<u64> {
    std::fs::symlink_metadata(path).ok().map(|m| m.ino())
}

impl Reads {
    fn of(root: &Path) -> Reads {
        let mut links = HashSet::new();
        follow(&root.join(MANIFEST), &mut links);
        let package = load(root.to_path_buf(), PluginScope::Machine);
        if let Some(package) = &package {
            let patterns: BTreeSet<String> = package.info.panes.iter().flat_map(|p| page_patterns(package, p)).collect();
            for pattern in &patterns {
                // A link inside the package is covered by the package; one that leaves it is not.
                let start = pattern_start(pattern);
                let dir = root.join(start);
                let dir = follow(&dir, &mut links).unwrap_or(dir);
                let mut left = MODULE_ENTRIES;
                file_links(&dir, 0, &mut left, &mut links);
            }
        }
        Reads { manifest: package.map(|p| p.info), links }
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

/// Follows each link under `dir` that a page's files are read through.
fn file_links(dir: &Path, depth: usize, left: &mut usize, links: &mut HashSet<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_symlink() {
            follow(&entry.path(), links);
        } else if kind.is_dir() && depth < MODULE_DEPTH && !entry.file_name().to_str().is_some_and(page_skipped) {
            file_links(&entry.path(), depth + 1, left, links);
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
    fn anything_inside_a_package_reads_that_package_and_anything_outside_reads_none() {
        let folder = fresh("inside");
        page(&folder, "p", "web/index.html", "\"web/*\"");
        page(&folder, "q", "index.html", "\"index.html\", \"app.js\"");
        write(&folder.join("p/web/index.html"), "x");
        write(&folder.join("q/app.js"), "x");
        let outer = folder.parent().unwrap();
        let interest = interest(&folder);
        check(&interest, &folder, &[
            ("p/target/debug/a.o", "p"),
            ("p/node_modules/y/y.js", "p"),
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
        let common = if folded { "_common p" } else { "_common" };
        check(&interest(&folder), &folder, &[("p/web/other.js", "p"), ("_common/app.js", common)]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_page_file_linked_to_a_sibling_folder_is_read_there() {
        let folder = fresh("sibling");
        page(&folder, "p", "web/index.html", "\"web/*\"");
        write(&folder.join("_common/app.js"), "x");
        link("../../_common/app.js", &folder.join("p/web/app.js"));
        check(&interest(&folder), &folder, &[("_common/app.js", "_common p"), ("_common/other.js", "_common")]);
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
            ("away/target/debug/x", "away"),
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
