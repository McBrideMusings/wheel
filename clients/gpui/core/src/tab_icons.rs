//! Which program tile a pane draws (Rex's tab glyphs): the program holding a terminal's
//! foreground, as wheeld names it, looked up by command name in the catalogue in `tab_glyphs`.
//! A shell at its prompt has no tile of its own; an interpreter is known by the script it runs.

use wheel_proto::TermProgram;

pub use crate::tab_glyphs::GLYPHS;

/// One program's tile: its colours and its mark.
#[derive(Debug, PartialEq)]
pub struct Glyph {
    pub id: &'static str,
    pub name: &'static str,
    /// Command names and install paths besides `id` that run this program.
    pub names: &'static [&'static str],
    pub bg: u32,
    pub fg: u32,
    pub art: Art,
}

#[derive(Debug, PartialEq)]
pub enum Art {
    /// An SF Symbol, drawn in `fg`.
    Symbol(&'static str),
    /// Shapes in a 24-unit square, in paint order.
    Paths(&'static [Shape]),
}

#[derive(Debug, PartialEq)]
pub struct Shape {
    /// None draws in the tile's `fg`.
    pub color: Option<u32>,
    pub even_odd: bool,
    pub d: &'static str,
}

/// Script names that say nothing about the program: the folder above names it instead.
const GENERIC_STEMS: &[&str] = &["__main__", "main", "index", "app", "run", "launcher", "entrypoint", "cli"];
/// Folders a script sits in that say nothing about the program either.
const GENERIC_DIRS: &[&str] = &["bin", "dist", "lib", "src", "build", "out", "cli"];
/// Entries that name a shell: a shell is the terminal itself, never a tile.
const NEVER_MATCHED: &[&str] = &["bash", "zsh", "fish", "nushell", "shell-curl", "settings", "empty"];

/// The tile for the program a terminal runs; none at a shell prompt or for a program the
/// catalogue does not know.
pub fn for_program(program: &TermProgram) -> Option<&'static Glyph> {
    let name = program.name.trim_end_matches(".exe");
    let shell = wheel_proto::SHELLS.contains(&name);
    let interpreter = wheel_proto::runs_scripts(name);
    let mut candidates: Vec<String> = vec![];
    if interpreter && let Some(script) = &program.script {
        candidates.push(script.clone());
        let stem = script.rsplit_once('.').filter(|(base, _)| !base.ends_with('/') && !base.is_empty()).map(|(base, _)| base.to_owned());
        if let Some(stem) = &stem {
            candidates.push(stem.clone());
        }
        let file = stem.as_deref().unwrap_or(script).rsplit('/').next().unwrap_or_default();
        if GENERIC_STEMS.contains(&file) {
            let named = script.rsplit('/').skip(1).find(|dir| !GENERIC_DIRS.contains(dir));
            candidates.extend(named.map(str::to_owned));
        }
    } else if shell {
        return None;
    }
    candidates.extend([program.argv0.clone(), program.path.clone(), name.to_owned()]);
    candidates.iter().filter(|c| !c.is_empty()).find_map(|c| lookup(c))
}

/// The tile for an agent harness's own program (`claude`, `codex`, `pi`).
pub fn for_harness(harness: &str) -> Option<&'static Glyph> {
    GLYPHS.iter().find(|g| g.id == harness)
}

/// The tile of one of Wheel's own pane kinds (`terminal`, `browser`). Call it from a `const` item,
/// so a kind with no tile fails the build instead of the draw.
pub const fn own(id: &str) -> &'static Glyph {
    let mut i = 0;
    while i < GLYPHS.len() {
        if same(GLYPHS[i].id.as_bytes(), id.as_bytes()) {
            return &GLYPHS[i];
        }
        i += 1;
    }
    panic!("the catalogue has no tile of that id")
}

const fn same(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The entry whose key is `candidate`, or ends it after a `/`, comparing ASCII letters without
/// case; the longest such key wins. A key such as `./gradlew` names a file run from its own
/// folder, so it matches without the `./`.
fn lookup(candidate: &str) -> Option<&'static Glyph> {
    let c = candidate.as_bytes();
    GLYPHS
        .iter()
        .filter(|g| !NEVER_MATCHED.contains(&g.id))
        .flat_map(|g| std::iter::once(g.id).chain(g.names.iter().copied()).map(move |k| (k.trim_start_matches("./").as_bytes(), g)))
        .filter(|(key, _)| {
            c.len() >= key.len() && c[c.len() - key.len()..].eq_ignore_ascii_case(key) && (c.len() == key.len() || c[c.len() - key.len() - 1] == b'/')
        })
        .max_by_key(|(key, _)| key.len())
        .map(|(_, g)| g)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, argv0: &str, script: Option<&str>) -> Option<&'static str> {
        for_program(&TermProgram { name: name.into(), path: format!("usr/local/bin/{name}"), argv0: argv0.into(), script: script.map(Into::into) }).map(|g| g.id)
    }

    #[test]
    fn a_command_name_or_one_of_its_other_names_picks_the_tile() {
        assert_eq!(run("wrangler", "wrangler", None), Some("cloudflare"));
        assert_eq!(run("nvim", "NVIM", None), Some("neovim"), "letters compare without case");
        assert_eq!(run("python3.12", "python3.12", None), Some("python"));
        assert_eq!(run("lazygit", "lazygit", None), Some("gitchanges"));
    }

    #[test]
    fn an_interpreter_or_a_shell_running_a_script_is_known_by_the_script() {
        assert_eq!(run("python3.12", "python3", Some("tools/ladybird.py")), Some("ladybird"));
        assert_eq!(run("node", "node", Some("node_modules/pi-coding-agent/dist/cli.js")), Some("pi"), "an install path ends the key");
        assert_eq!(run("sh", "sh", Some("app/gradlew")), Some("gradle"), "a shebang wrapper runs under its shell; `./gradlew` matches without the `./`");
        assert_eq!(run("node", "node", Some("lib/node_modules/wrangler/bin/index.js")), Some("cloudflare"), "a generic script name is named by its folder");
        assert_eq!(run("node", "node", Some("work/foo/dist/index.js")), Some("node"), "an unknown script falls back to the interpreter");
    }

    #[test]
    fn a_shell_at_its_prompt_and_an_unknown_program_have_no_tile() {
        assert_eq!(run("zsh", "zsh", None), None);
        assert_eq!(run("bash", "bash", None), None);
        assert_eq!(run("frobnicate", "frobnicate", None), None);
    }

    #[test]
    fn every_entry_has_a_mark_and_the_catalogue_holds_all_174() {
        assert_eq!(GLYPHS.len(), 174);
        let mut ids: Vec<&str> = GLYPHS.iter().map(|g| g.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 174, "ids are unique");
        for g in GLYPHS {
            match g.art {
                Art::Symbol(s) => assert!(!s.is_empty(), "{}", g.id),
                Art::Paths(shapes) => assert!(shapes.iter().all(|s| s.d.starts_with('M')), "{}", g.id),
            }
        }
        assert_eq!(for_harness("claude").map(|g| g.id), Some("claude"));
    }
}
