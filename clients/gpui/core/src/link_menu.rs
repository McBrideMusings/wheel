//! What a right-click on a transcript link offers. A file link: Attach as context, Copy ▸
//! (absolute path, relative path, filename), Open in ▸ (the code editors macOS offers for the
//! file, then its default app) and, for a file on this Mac, Show in Finder. A page link: Attach as context, Copy link and
//! Open in ▸ Default browser.

/// One row of the link menu's first level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkItem {
    Attach,
    /// A file's Copy ▸ submenu.
    Copy,
    /// A page's address, copied at once.
    CopyLink,
    /// The Open in ▸ submenu.
    OpenIn,
    Reveal,
}

const FILE_ITEMS: [LinkItem; 4] = [LinkItem::Attach, LinkItem::Copy, LinkItem::OpenIn, LinkItem::Reveal];
/// A file on another machine's wheeld, which Finder cannot show.
const REMOTE_FILE_ITEMS: [LinkItem; 3] = [LinkItem::Attach, LinkItem::Copy, LinkItem::OpenIn];
const WEB_ITEMS: [LinkItem; 3] = [LinkItem::Attach, LinkItem::CopyLink, LinkItem::OpenIn];

impl LinkItem {
    /// The first level's rows, for a page link when `web`, else for a file link, on another
    /// machine when `remote`.
    pub fn all(web: bool, remote: bool) -> &'static [LinkItem] {
        match (web, remote) {
            (true, _) => &WEB_ITEMS,
            (false, false) => &FILE_ITEMS,
            (false, true) => &REMOTE_FILE_ITEMS,
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            LinkItem::Attach => "attach",
            LinkItem::Copy => "copy",
            LinkItem::CopyLink => "copy-link",
            LinkItem::OpenIn => "open",
            LinkItem::Reveal => "reveal",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            LinkItem::Attach => "Attach as context",
            LinkItem::Copy => "Copy",
            LinkItem::CopyLink => "Copy link",
            LinkItem::OpenIn => "Open in",
            LinkItem::Reveal => "Show in Finder",
        }
    }
    /// The row opens a submenu rather than doing something.
    pub fn submenu(self) -> bool {
        matches!(self, LinkItem::Copy | LinkItem::OpenIn)
    }
    /// A separator sits before this row.
    pub fn separated_above(self) -> bool {
        self == LinkItem::OpenIn
    }
}

/// The Copy ▸ submenu of a file link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyItem {
    Absolute,
    Relative,
    Filename,
}

impl CopyItem {
    pub const ALL: [CopyItem; 3] = [CopyItem::Absolute, CopyItem::Relative, CopyItem::Filename];
    pub fn id(self) -> &'static str {
        match self {
            CopyItem::Absolute => "copy-absolute",
            CopyItem::Relative => "copy-relative",
            CopyItem::Filename => "copy-filename",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            CopyItem::Absolute => "Absolute path",
            CopyItem::Relative => "Relative path",
            CopyItem::Filename => "Filename",
        }
    }
    /// What this item copies for the absolute `path`, with `folder` the space's folder.
    pub fn text(self, path: &str, folder: &str) -> String {
        match self {
            CopyItem::Absolute => path.to_owned(),
            CopyItem::Relative => relative_to(path, folder),
            CopyItem::Filename => path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_owned(),
        }
    }
}

/// `path` relative to `folder`; `path` itself when it lies outside the folder.
pub fn relative_to(path: &str, folder: &str) -> String {
    let folder = folder.trim_end_matches('/');
    if folder.is_empty() {
        return path.to_owned();
    }
    match path.strip_prefix(folder).and_then(|rest| rest.strip_prefix('/')) {
        Some(rest) if !rest.is_empty() => rest.to_owned(),
        _ => path.to_owned(),
    }
}

/// `path` joined to `dir` when it is relative, with `~/` expanded, and `.` and `..` parts folded.
pub fn absolute(path: &str, dir: &str) -> String {
    let path = crate::chat_links::expand_home(path);
    let joined = if path.starts_with('/') || dir.is_empty() { path } else { format!("{}/{path}", dir.trim_end_matches('/')) };
    let mut parts: Vec<&str> = vec![];
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Bundle ids of the code editors Open in ▸ lists, when macOS offers them for the file.
const EDITORS: [&str; 16] = [
    "com.microsoft.VSCode",
    "com.microsoft.VSCodeInsiders",
    "com.vscodium",
    "com.todesktop.230313mzl4w4u92",
    "com.exafunction.windsurf",
    "dev.zed.Zed",
    "dev.zed.Zed-Preview",
    "com.apple.dt.Xcode",
    "com.sublimetext.4",
    "com.sublimetext.3",
    "com.panic.Nova",
    "com.barebones.bbedit",
    "com.macromates.TextMate",
    "com.coteditor.CotEditor",
    "org.vim.MacVim",
    "com.github.atom",
];

/// Whether the app with bundle id `bundle` is a code editor (every JetBrains IDE counts).
pub fn is_code_editor(bundle: &str) -> bool {
    EDITORS.contains(&bundle) || bundle.starts_with("com.jetbrains.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_paths_inside_and_outside_the_folder() {
        assert_eq!(CopyItem::Relative.text("/w/proj/src/a.rs", "/w/proj"), "src/a.rs");
        assert_eq!(CopyItem::Relative.text("/w/proj/src/a.rs", "/w/proj/"), "src/a.rs");
        assert_eq!(CopyItem::Relative.text("/w/project2/a.rs", "/w/proj"), "/w/project2/a.rs");
        assert_eq!(CopyItem::Relative.text("/w/proj", "/w/proj"), "/w/proj");
        assert_eq!(CopyItem::Filename.text("/w/proj/src/a.rs", "/w/proj"), "a.rs");
        assert_eq!(CopyItem::Absolute.text("/w/proj/src/a.rs", "/w/proj"), "/w/proj/src/a.rs");
    }

    #[test]
    fn makes_paths_absolute() {
        assert_eq!(absolute("src/a.rs", "/w/proj"), "/w/proj/src/a.rs");
        assert_eq!(absolute("./src/../b.rs", "/w/proj/"), "/w/proj/b.rs");
        assert_eq!(absolute("/etc/hosts", "/w/proj"), "/etc/hosts");
    }

    #[test]
    fn menus_in_order() {
        let titles = |web, remote| LinkItem::all(web, remote).iter().map(|i| i.title()).collect::<Vec<_>>();
        assert_eq!(titles(false, false), ["Attach as context", "Copy", "Open in", "Show in Finder"]);
        assert_eq!(titles(false, true), ["Attach as context", "Copy", "Open in"], "Finder cannot show another machine's file");
        assert_eq!(titles(true, false), ["Attach as context", "Copy link", "Open in"]);
        assert!(is_code_editor("dev.zed.Zed") && is_code_editor("com.jetbrains.rustrover") && !is_code_editor("com.apple.Preview"));
    }
}
