//! The one-time move of a saved layout from a directory on each space to a directory on each
//! pane (epic wheel-wiunh). Removed once every machine has loaded and saved the new shape.

use serde_json::{Map, Value};

/// Give every pane of every saved space without a directory the directory its space had, and drop
/// the space's own. A space named something other than its folder was renamed by someone, and
/// stays so. Says whether anything changed; a layout already in the new shape is left alone.
pub fn space_directories_to_panes(layout: &mut Value) -> bool {
    let Some(spaces) = layout.get_mut("spaces").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for space in spaces {
        let Some(space) = space.as_object_mut() else {
            continue;
        };
        let Some(Value::String(dir)) = space.remove("cwd") else {
            continue;
        };
        changed = true;
        // A space held its folder resolved through symlinks, and its panes take it as it was.
        let dir = std::fs::canonicalize(&dir).map_or(dir, |real| real.display().to_string());
        let folder = std::path::Path::new(&dir)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let name = space.get("name").and_then(Value::as_str);
        if name.is_some() && name != folder.as_deref() {
            space.insert("renamed".into(), Value::Bool(true));
        }
        for key in ["root", "popped", "backgrounded"] {
            match space.get_mut(key) {
                Some(Value::Array(trees)) => trees.iter_mut().for_each(|t| give_directory(t, &dir)),
                Some(tree) => give_directory(tree, &dir),
                None => {}
            }
        }
    }
    changed
}

fn give_directory(node: &mut Value, dir: &str) {
    let Some(node) = node.as_object_mut() else {
        return;
    };
    if node.get("node").and_then(Value::as_str) == Some("pane") {
        if !node.get("cwd").is_some_and(Value::is_string) {
            node.insert(
                "cwd".into(),
                Value::String(files_root(node).unwrap_or(dir).to_string()),
            );
        }
        return;
    }
    for key in ["a", "b"] {
        if let Some(child) = node.get_mut(key) {
            give_directory(child, dir);
        }
    }
}

/// The folder a Files pane shows, which is the directory it holds.
fn files_root(pane: &Map<String, Value>) -> Option<&str> {
    (pane.get("kind").and_then(Value::as_str) == Some("files"))
        .then(|| pane.get("root").and_then(Value::as_str))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_pane_without_a_directory_takes_its_old_space_s() {
        let mut layout = json!({"spaces": [{
            "id": "s1", "name": "wheel", "cwd": "/w/wheel",
            "root": {"node": "split", "id": "x1", "axis": "horizontal", "ratio": 0.5,
                "a": {"node": "pane", "id": "p1", "kind": "empty"},
                "b": {"node": "pane", "id": "p2", "kind": "terminal", "term": "t1", "cwd": "/w/other"}},
            "popped": [{"node": "pane", "id": "p3", "kind": "files", "root": "/w/wheel/docs"}],
            "backgrounded": [{"node": "pane", "id": "p4", "kind": "browser", "url": "about:blank"}]
        }, {"id": "s2", "name": "Mine", "cwd": "/w/wheel2", "root": {"node": "pane", "id": "p5", "kind": "empty"}}]});
        assert!(space_directories_to_panes(&mut layout));
        let s = &layout["spaces"][0];
        assert!(s.get("cwd").is_none() && s.get("renamed").is_none());
        assert_eq!(s["root"]["a"]["cwd"], "/w/wheel");
        assert_eq!(s["root"]["b"]["cwd"], "/w/other");
        assert_eq!(s["popped"][0]["cwd"], "/w/wheel/docs");
        assert_eq!(s["backgrounded"][0]["cwd"], "/w/wheel");
        assert_eq!(layout["spaces"][1]["renamed"], true);
        assert_eq!(layout["spaces"][1]["root"]["cwd"], "/w/wheel2");
        assert!(
            !space_directories_to_panes(&mut layout),
            "the new shape is left alone"
        );
    }
}
