mod common;

use common::*;
use serde_json::{Value as Json, json};

fn pane(actions: Rec) -> PaneRuntime {
    let h = host(
        |name, _| match name {
            "kennel.routes" => json!({ "value": ["Routes", "  /p  →  work", "Profiles", "  work  ~/.claude-work"] }),
            "kennel.which" => json!({ "value": ["profile\twork"] }),
            "kennel.doctor" => json!({ "value": ["Hooks", "ok  hooks.json parses"], "error": "kennel doctor: exit 1" }),
            _ => Json::Null,
        },
        actions,
    );
    PaneRuntime::new(&read("plugins/kennel/panes/kennel.luau"), Default::default(), "pane", Limits::default(), h).unwrap()
}

/// The text of every cell of every row of every Table below `node`.
fn cells(node: &PaneNode) -> Vec<String> {
    let mut out = vec![];
    for t in nodes_of(node, "Table") {
        for s in prop(&t, "sections").as_array().into_iter().flatten() {
            for r in s["rows"].as_array().into_iter().flatten() {
                for c in r["cells"].as_array().into_iter().flatten() {
                    out.push(c["text"].as_str().unwrap_or("").to_owned());
                }
            }
        }
    }
    out
}

fn button<'a>(tree: &'a PaneNode, label: &str) -> PaneNode {
    nodes_of(tree, "Button").into_iter().find(|b| texts_child(b).first().map(String::as_str) == Some(label)).expect(label)
}

#[test]
fn the_view_runs_once_and_each_change_redraws_through_a_flush() {
    let calls = rec();
    let mut rt = pane(calls.clone());
    let tree = rt.view(&json!({ "cwd": "/p" })).unwrap();
    assert!(rt.mounted());
    let texts = texts_child(&tree);
    assert!(texts.iter().any(|t| t == "This folder (p)  profile: work"), "{texts:?}");
    assert!(cells(&tree).contains(&"/p".to_owned()) && cells(&tree).contains(&"work".to_owned()));

    // Add carries the defaults the view shows: the space's folder and the first profile.
    let add = button(&tree, "Add route");
    rt.send(&prop(&add, "action")).unwrap();
    assert_eq!(calls.borrow()[0].0, "kennel.route_add");
    same(&calls.borrow()[0].1, json!({ "path": "/p", "profile": "work", "permanent": false, "dir": "/p" }));
    rt.send(&json!({ "type": "path", "value": "/q" })).unwrap();
    let tree = rt.flush(None).unwrap().expect("the path wrote");
    same(&prop(&button(&tree, "Add route"), "action"), json!({ "type": "add", "dir": "/p", "path": "/q", "profile": "work" }));

    rt.send(&json!({ "action": "kennel.route_add", "result": { "code": 0, "stdout": "kennel: added /q\n", "stderr": "" } })).unwrap();
    let tree = rt.flush(None).unwrap().expect("the answer wrote");
    assert!(texts_child(&tree).contains(&"added /q".to_owned()));
    same(&prop(&button(&tree, "Add route"), "action")["path"], json!("/p"));

    rt.send(&json!({ "type": "view", "value": ["doctor"] })).unwrap();
    let tree = rt.flush(None).unwrap().expect("the view change wrote");
    assert!(cells(&tree).contains(&"hooks.json parses".to_owned()), "{:?}", cells(&tree));
    assert!(texts_child(&tree).contains(&"kennel doctor: exit 1".to_owned()));
    assert!(!texts_child(&tree).iter().any(|t| t.starts_with("This folder")));

    rt.send(&json!({ "type": "vault", "name": "vault_rm", "args": { "item": "x" }, "ask": "Remove x?", "label": "Remove" })).unwrap();
    let tree = rt.flush(None).unwrap().expect("the confirmation wrote");
    let dialog = nodes_of(&tree, "ConfirmationDialog").into_iter().next().expect("a dialog");
    same(&prop(&dialog, "presented"), json!(true));
    same(&prop(&dialog, "title"), json!("Remove x?"));
    rt.send(&json!({ "type": "confirmed" })).unwrap();
    assert_eq!(calls.borrow()[1].0, "kennel.vault_rm");
    assert_eq!(rt.view_runs(), 1);
}
