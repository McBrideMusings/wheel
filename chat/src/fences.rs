//! What a reply's fences and inline code draw beyond text, shared by both apps (ADR-0067).

/// What one line of a ```diff or ```patch fence is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DiffFenceKind {
    File,
    Hunk,
    Added,
    Removed,
    Context,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DiffFenceLine {
    pub kind: DiffFenceKind,
    pub text: String,
}

/// The lines of a unified diff, each tagged by what it is, when `language` names a diff.
/// `---`/`+++` headers and `diff --git` lines are file headers, not removals and additions.
#[uniffi::export]
pub fn diff_fence(language: Option<String>, code: String) -> Option<Vec<DiffFenceLine>> {
    if !matches!(language?.to_lowercase().as_str(), "diff" | "patch") {
        return None;
    }
    let mut lines: Vec<&str> = code.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut in_hunk = false;
    let header = ["diff ", "index ", "--- ", "+++ ", "new file mode", "deleted file mode", "similarity index", "rename "];
    Some(lines.into_iter().map(|line| {
        if line.starts_with("diff ") {
            in_hunk = false;
        }
        let changed = if line.starts_with('+') {
            DiffFenceKind::Added
        } else if line.starts_with('-') {
            DiffFenceKind::Removed
        } else {
            DiffFenceKind::Context
        };
        let kind = if in_hunk && line.starts_with(['+', '-', ' ']) {
            changed
        } else if line.starts_with("@@") {
            in_hunk = true;
            DiffFenceKind::Hunk
        } else if header.iter().any(|h| line.starts_with(h)) {
            DiffFenceKind::File
        } else {
            changed
        };
        DiffFenceLine { kind, text: line.to_owned() }
    }).collect())
}

/// The colour an inline code span names, as its hex digits in lower case: `#` and 3, 6 or 8 of them.
#[uniffi::export]
pub fn hex_swatch(code: String) -> Option<String> {
    let digits = code.strip_prefix('#')?;
    (matches!(digits.len(), 3 | 6 | 8) && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| digits.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use DiffFenceKind::*;

    fn kinds(code: &str) -> Vec<DiffFenceKind> {
        diff_fence(Some("diff".into()), code.into()).unwrap().into_iter().map(|l| l.kind).collect()
    }

    #[test]
    fn a_diff_fence_tags_headers_hunks_and_changed_lines() {
        assert_eq!(kinds("--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n"), [File, File, Hunk, Context, Removed, Added]);
        assert_eq!(kinds("--- a/q.sql\n+++ b/q.sql\n@@ -1 +1 @@\n--- note\n+++ other\n"), [File, File, Hunk, Removed, Added]);
        assert!(diff_fence(Some("rust".into()), "+a".into()).is_none());
    }

    #[test]
    fn only_a_whole_hex_colour_is_a_swatch() {
        assert_eq!(hex_swatch("#0A84FF".into()).as_deref(), Some("0a84ff"));
        for not in ["#12", "#1234", "0a84ff", "#0a84fg", "#0a84ff "] {
            assert!(hex_swatch(not.into()).is_none(), "{not}");
        }
    }
}
