//! Every colour the client chooses names a `racks.rs` token (bead wheel-grl9.1.4).
//! Page-given colours (`view/plugin_*.rs`), title.rs's system colour name table and the bodies
//! of `#[cfg(test)]` modules are exempt.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// A `0x` literal of 6 or 8 hex digits, with or without `_` separators or an integer suffix.
fn hex_literals(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut found = 0;
    let mut i = 0;
    while i + 1 < bytes.len() {
        let boundary = i == 0 || !ident(bytes[i - 1]);
        if boundary && bytes[i] == b'0' && bytes[i + 1] == b'x' {
            let body = &bytes[i + 2..];
            let digits = body.iter().take_while(|b| b.is_ascii_hexdigit() || **b == b'_').count();
            let clean = body[..digits].iter().filter(|b| **b != b'_').count();
            let rest = &body[digits..];
            let suffix = rest.iter().take_while(|b| ident(**b)).count();
            let typed = suffix == 0 || matches!(&rest[..suffix], b"u32" | b"u64" | b"i32" | b"i64" | b"usize");
            if (clean == 6 || clean == 8) && typed {
                found += 1;
            }
            i += 2 + digits + suffix;
        } else {
            i += 1;
        }
    }
    found
}

/// A colour built from numbers: `rgb(`, `rgba(` or `hsla(` called with a numeric first argument.
fn numeric_colour_call(line: &str) -> bool {
    ["rgb(", "rgba(", "hsla("].iter().any(|name| {
        line.match_indices(name).any(|(at, _)| {
            let before_ok = at == 0 || !ident(line.as_bytes()[at - 1]);
            let first = line[at + name.len()..].trim_start().bytes().next();
            before_ok && first.is_some_and(|b| b.is_ascii_digit() || b == b'-' || b == b'.')
        })
    })
}

/// The 1-based lines inside a `#[cfg(test)] mod … { … }` body, found by brace depth.
fn test_module_lines(text: &str) -> Vec<bool> {
    let lines: Vec<&str> = text.lines().collect();
    let mut inside = vec![false; lines.len()];
    let mut depth: Option<i32> = None;
    for (n, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if depth.is_none() && n > 0 && lines[n - 1].trim() == "#[cfg(test)]" && t.starts_with("mod ") && t.trim_end().ends_with('{') {
            depth = Some(0);
        }
        if let Some(d) = depth.as_mut() {
            inside[n] = true;
            *d += line.matches('{').count() as i32 - line.matches('}').count() as i32;
            if *d <= 0 {
                depth = None;
            }
        }
    }
    inside
}

/// `(file under src, text on the line, why)`: hex that is not a colour.
const NOT_COLOUR: &[(&str, &str, &str)] = &[];

#[test]
fn no_raw_colour_in_the_client() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut bad = Vec::new();
    for file in files {
        let rel = file.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        if rel.starts_with("view/plugin_") {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        let tests = test_module_lines(&text);
        for (n, line) in text.lines().enumerate() {
            let t = line.trim_start();
            if tests[n] || t.starts_with("//") {
                continue;
            }
            let name_table = rel == "view/title.rs" && t.starts_with('"') && t.contains("=> 0x");
            if name_table || NOT_COLOUR.iter().any(|(f, s, _)| *f == rel && line.contains(s)) {
                continue;
            }
            if hex_literals(line) > 0 || numeric_colour_call(line) {
                bad.push(format!("{rel}:{}: {}", n + 1, t.trim_end()));
            }
        }
    }
    assert!(bad.is_empty(), "raw colours outside racks.rs; name a token:\n{}", bad.join("\n"));
}

#[test]
fn the_guard_catches_every_raw_form() {
    assert_eq!(hex_literals(".bg(rgb(0x7fb89a))"), 1);
    assert_eq!(hex_literals("let c = 0x7fb89a_u32;"), 1);
    assert_eq!(hex_literals("let c = 0x7f_b8_9a;"), 1);
    assert_eq!(hex_literals("let c = 0xFFFFFF14;"), 1);
    assert_eq!(hex_literals("let k = 0x24; let m = 0xffff;"), 0);
    assert!(numeric_colour_call(".bg(gpui::hsla(0.33, 0.4, 0.5, 1.))"));
    assert!(numeric_colour_call(".bg(rgb(255, 0, 0))"));
    assert!(!numeric_colour_call(".bg(rgb(crate::racks::ACCENT))"));
    assert!(!numeric_colour_call("fill(bounds, rgb_hsla(frame.background))"));
    let text = "#[cfg(test)]\nmod tests {\n    fn f() {\n        let _ = 0x7fb89a;\n    }\n}\nfn live() { let _ = 0x7fb89a; }";
    assert_eq!(test_module_lines(text), vec![false, true, true, true, true, true, false]);
}
