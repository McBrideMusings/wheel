//! Ports FineGrainedTests.swift (WheelLuau): `ui.state`, `ui.computed` and keyed `ui.each`. A view
//! that binds one runs once, and a flush returns the whole tree as it draws now when a computation
//! wrote something (the GPUI client reconciles whole trees, so there are no handles or ViewOps).
//! The last tests drive a `PluginPane` the way the client does.

mod common;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use common::*;
use serde_json::{Value as Json, json};
use wheel_luau::pane::{Effect, PluginPane};

const COUNTER: &str = r#"
local function init(p) return p or { count = ui.state(0), other = ui.state("x") } end
local function update(state, msg)
    if msg.type == "inc" then state.count:set(state.count:get() + 1) end
    if msg.type == "other" then state.other:set(msg.value) end
end
local function view(state)
    local label = ui.computed(function() return "Count " .. state.count:get() end)
    return ui.Column{
        ui.Text{ text = label },
        ui.Text{ text = state.other },
        ui.Text("static"),
        ui.Button{ label = "Add", action = { type = "inc" } },
    }
end
return { init = init, update = update, view = view }
"#;

fn flushed(rt: &mut PaneRuntime, changed: Option<&str>) -> Option<PaneNode> {
    rt.flush(changed).unwrap()
}

#[test]
fn one_state_change_rewrites_its_prop_without_running_view() {
    let mut rt = new(COUNTER);
    let tree = rt.view(&json!({})).unwrap();
    assert!(rt.mounted());
    assert_eq!(rt.view_runs(), 1);
    assert_eq!(text(&tree.children[0]).as_deref(), Some("Count 0"));
    assert_eq!(text(&tree.children[1]).as_deref(), Some("x"));
    rt.send(&json!({ "type": "inc" })).unwrap();
    let tree = flushed(&mut rt, None).expect("a write");
    assert_eq!(texts_children(&tree)[..3], ["Count 1", "x", "static"]);
    assert_eq!(rt.view_runs(), 1);
}

#[test]
fn a_set_to_the_same_value_writes_nothing() {
    let mut rt = new(COUNTER);
    rt.view(&json!({})).unwrap();
    rt.send(&json!({ "type": "other", "value": "x" })).unwrap();
    assert!(flushed(&mut rt, None).is_none());
}

#[test]
fn a_view_without_bindings_is_the_whole_view_model() {
    let mut rt = new("return { view = function() return ui.Text('hi') end }");
    rt.view(&json!({})).unwrap();
    assert!(!rt.mounted());
    assert!(flushed(&mut rt, None).is_none());
}

#[test]
fn state_json_is_the_states_values() {
    let mut rt = new(COUNTER);
    rt.view(&json!({})).unwrap();
    rt.send(&json!({ "type": "inc" })).unwrap();
    same(&rt.state().unwrap(), json!({ "count": 1, "other": "x" }));
}

const LIST: &str = r#"
local function init(p) return p or { items = ui.state({ { id = "a", n = 1 }, { id = "b", n = 2 }, { id = "c", n = 3 } }), runs = 0 } end
local function update(state, msg)
    local items = state.items:get()
    if msg.type == "reverse" then
        local out = {}
        for i = #items, 1, -1 do table.insert(out, items[i]) end
        state.items:set(out)
    elseif msg.type == "bump" then
        local out = {}
        for _, it in items do table.insert(out, { id = it.id, n = if it.id == msg.id then it.n + 10 else it.n }) end
        state.items:set(out)
    elseif msg.type == "drop" then
        local out = {}
        for _, it in items do if it.id ~= msg.id then table.insert(out, it) end end
        state.items:set(out)
    elseif msg.type == "add" then
        local out = table.clone(items)
        table.insert(out, { id = msg.id, n = 0 })
        state.items:set(out)
    end
end
local function view(state)
    return ui.Column{
        ui.Text("head"),
        ui.each(state.items, "id", function(item, key)
            state.runs += 1
            local local_state = ui.state(key .. "!")
            return ui.Row{
                ui.Text{ text = ui.computed(function() return item:get().id .. "=" .. item:get().n end) },
                ui.Text{ text = local_state },
            }
        end),
    }
end
return { init = init, update = update, view = view }
"#;

fn keys(tree: &PaneNode) -> Vec<Json> {
    tree.children.iter().map(|c| prop(c, "key")).collect()
}

fn item_texts(tree: &PaneNode) -> Vec<String> {
    tree.children[1..].iter().map(|row| texts_children(row).join(" ")).collect()
}

fn runs(rt: &PaneRuntime) -> Json {
    rt.state().unwrap()["runs"].clone()
}

#[test]
fn each_keeps_items_by_key() {
    let mut rt = new(LIST);
    let tree = rt.view(&json!({})).unwrap();
    assert_eq!(keys(&tree), [Json::Null, json!("a"), json!("b"), json!("c")]);
    assert_eq!(item_texts(&tree), ["a=1 a!", "b=2 b!", "c=3 c!"]);

    // Reverse: the items move, and no item function runs.
    rt.send(&json!({ "type": "reverse" })).unwrap();
    let tree = flushed(&mut rt, None).expect("a children write");
    assert_eq!(keys(&tree), [Json::Null, json!("c"), json!("b"), json!("a")]);
    same(&runs(&rt), json!(3));

    // A changed item rewrites its own text.
    rt.send(&json!({ "type": "bump", "id": "b" })).unwrap();
    let tree = flushed(&mut rt, None).expect("a write");
    assert_eq!(item_texts(&tree), ["c=3 c!", "b=12 b!", "a=1 a!"]);

    // A new key runs the function once; a dropped key leaves.
    rt.send(&json!({ "type": "add", "id": "d" })).unwrap();
    let tree = flushed(&mut rt, None).expect("a children write");
    assert_eq!(item_texts(&tree).last().map(String::as_str), Some("d=0 d!"));
    same(&runs(&rt), json!(4));
    rt.send(&json!({ "type": "drop", "id": "a" })).unwrap();
    let tree = flushed(&mut rt, None).expect("a children write");
    assert_eq!(keys(&tree), [Json::Null, json!("c"), json!("b"), json!("d")]);
    same(&runs(&rt), json!(4));
}

#[test]
fn a_duplicate_each_key_is_an_error() {
    let mut rt = new(r#"return { view = function() return ui.Column{ ui.each(ui.state({ "a", "a" }), nil, function(_, k) return ui.Text(k) end) } end }"#);
    let e = err(rt.view(&json!({})));
    assert!(e.message().contains("two items have the key a"), "{e}");
}

const FEEDS: &str = r#"
local function view(state, data)
    local q = ui.state("one")
    state.q = q
    return ui.Column{
        ui.Text{ text = ui.computed(function()
            local v = data.feed("items", { q = q:get() })
            return if v == nil then "none" else v
        end) },
    }
end
local function update(state, msg) state.q:set(msg.q) end
return { view = view, update = update }
"#;

#[test]
fn a_feed_read_in_a_computed_is_live_and_its_change_rewrites() {
    let values: Rc<RefCell<HashMap<String, Json>>> = Rc::default();
    let feed = {
        let values = values.clone();
        move |name: &str, params: &Json| values.borrow().get(&format!("{name} {}", params["q"].as_str().unwrap_or(""))).cloned().unwrap_or(Json::Null)
    };
    let mut rt = PaneRuntime::new(FEEDS, HashMap::new(), "pane", Limits::default(), host_feed(feed)).unwrap();
    let tree = rt.view(&json!({})).unwrap();
    let one = wheel_luau::feed_key("items", &json!({ "q": "one" }));
    assert_eq!(rt.feeds(), [one.clone()]);
    assert_eq!(text(&tree.children[0]).as_deref(), Some("none"));
    values.borrow_mut().insert("items one".into(), json!("first"));
    let tree = flushed(&mut rt, Some(&format!("feed:{one}"))).expect("a write");
    assert_eq!(text(&tree.children[0]).as_deref(), Some("first"));
    // A changed param moves the computation to the other feed.
    rt.send(&json!({ "q": "two" })).unwrap();
    flushed(&mut rt, None);
    assert_eq!(rt.feeds(), [wheel_luau::feed_key("items", &json!({ "q": "two" }))]);
    // The feed it left no longer re-runs anything.
    assert!(flushed(&mut rt, Some(&format!("feed:{one}"))).is_none());
}

#[test]
fn a_reload_mounts_the_new_view() {
    let mut rt = new(COUNTER);
    rt.view(&json!({})).unwrap();
    rt.send(&json!({ "type": "inc" })).unwrap();
    rt.reload(&COUNTER.replace("\"Count \"", "\"N \""), HashMap::new()).unwrap();
    assert!(!rt.mounted());
    let tree = rt.view(&json!({})).unwrap();
    assert_eq!(text(&tree.children[0]).as_deref(), Some("N 1"));
    assert_eq!(rt.view_runs(), 2);
}

#[test]
fn a_canvas_in_a_mounted_view_draws_again_on_a_new_size() {
    let mut rt = new(r#"
local function view(state)
    state.s = ui.state(1)
    return ui.Column{ ui.Text{ text = state.s }, ui.Canvas{ key = "c", height = 10, draw = function(ctx, w, h) ctx:rect(0, 0, w, h) end } }
end
return { view = view }
"#);
    let tree = rt.view(&json!({})).unwrap();
    same(&prop(&tree.children[1], "commands"), json!([["rect", 0, 0, 0, 10]]));
    assert!(rt.set_canvas_size("c", 50.0, 10.0));
    let tree = flushed(&mut rt, Some("size:c")).expect("a write");
    same(&prop(&tree.children[1], "commands"), json!([["rect", 0, 0, 50, 10]]));
}

#[test]
fn a_canvas_built_inside_a_computed_draws_again_on_a_new_size() {
    let mut rt = new(r#"
local function view(state)
    local built = ui.computed(function()
        return ui.Canvas{ key = "c", height = 10, draw = function(ctx, w, h) ctx:rect(0, 0, w, h) end }
    end)
    return ui.Column{ ui.Text{ text = ui.computed(function() return tostring(built:get().commands[1][4]) end) } }
end
return { view = view }
"#);
    let tree = rt.view(&json!({})).unwrap();
    assert_eq!(text(&tree.children[0]).as_deref(), Some("0"));
    assert!(rt.set_canvas_size("c", 50.0, 10.0));
    let tree = flushed(&mut rt, Some("size:c")).expect("a write");
    assert_eq!(text(&tree.children[0]).as_deref(), Some("50"));
}

#[test]
fn a_failing_computed_fails_and_retries_on_the_next_flush() {
    let mut rt = new(r#"
local function view(state)
    state.n = ui.state(0)
    return ui.Column{ ui.Text{ text = ui.computed(function()
        if state.n:get() == 1 then error("boom") end
        return tostring(state.n:get())
    end) } }
end
local function update(state, msg) state.n:set(msg.n) end
return { view = view, update = update }
"#);
    rt.view(&json!({})).unwrap();
    rt.send(&json!({ "n": 1 })).unwrap();
    assert!(err(rt.flush(None)).message().contains("boom"));
    rt.send(&json!({ "n": 2 })).unwrap();
    let tree = flushed(&mut rt, None).expect("a write");
    assert_eq!(text(&tree.children[0]).as_deref(), Some("2"));
}

#[test]
fn a_computed_that_failed_runs_again_once_its_input_is_fixed() {
    let mut rt = new(r#"
local function view(state)
    state.n = ui.state({ x = "one" })
    local c = ui.computed(function() return state.n:get().x end)
    return ui.Column{ ui.Text{ text = c } }
end
local function update(state, msg) state.n:set(msg.x and { x = msg.x } or nil) end
return { view = view, update = update }
"#);
    rt.view(&json!({})).unwrap();
    rt.send(&json!({})).unwrap();
    assert!(rt.flush(None).is_err());
    rt.send(&json!({ "x": "two" })).unwrap();
    assert_eq!(text(&flushed(&mut rt, None).expect("a write").children[0]).as_deref(), Some("two"));
    rt.send(&json!({ "x": "three" })).unwrap();
    assert_eq!(text(&flushed(&mut rt, None).expect("a write after the retry").children[0]).as_deref(), Some("three"));
}

// MARK: the pane the GPUI client drives

fn pane_texts(pane: &PluginPane) -> Vec<String> {
    pane.component_texts().iter().filter_map(|r| r.get("text").cloned()).collect()
}

fn id_of(pane: &PluginPane, label: &str) -> String {
    pane.component_texts().iter().find(|r| r.get("label").map(String::as_str) == Some(label)).and_then(|r| r.get("id").cloned()).unwrap()
}

#[test]
fn a_press_in_a_mounted_pane_draws_the_new_value_without_running_view() {
    let mut pane = PluginPane::new();
    pane.load(COUNTER, HashMap::new(), "t.luau");
    assert_eq!(pane.error(), None);
    assert_eq!(pane_texts(&pane)[..2], ["Count 0", "x"]);
    let add = id_of(&pane, "Add");
    assert!(pane.press(&add));
    assert!(pane.press(&add));
    assert_eq!(pane.error(), None);
    assert_eq!(pane_texts(&pane)[..2], ["Count 2", "x"]);
    assert_eq!(pane.perf.renders, 1);
    assert_eq!(pane.perf.flushes, 2);
}

#[test]
fn a_mounted_pane_subscribes_its_live_feeds_and_a_feed_change_rewrites() {
    let mut pane = PluginPane::new();
    pane.load(FEEDS, HashMap::new(), "t.luau");
    let subscribed: Vec<(String, Json)> = pane.take_effects().into_iter().flat_map(|e| match e {
        Effect::Feeds { subscribe, .. } => subscribe,
        _ => Vec::new(),
    }).collect();
    assert_eq!(subscribed, [("items".to_owned(), json!({ "q": "one" }))]);
    assert_eq!(pane_texts(&pane), ["none"]);
    pane.feed_update("items", &json!({ "q": "one" }), Some(&json!("first")), None, false);
    assert_eq!(pane.error(), None);
    assert_eq!(pane_texts(&pane), ["first"]);
    assert_eq!(pane.perf.renders, 1);
}

#[test]
fn the_gallery_counter_and_keyed_list_change_in_the_pane() {
    let mut pane = PluginPane::new();
    pane.load(&read("plugins/gallery/panes/gallery.luau"), HashMap::new(), "gallery/panes/gallery.luau");
    assert_eq!(pane.error(), None);
    assert!(pane_texts(&pane).iter().any(|t| t == "Count 0"));
    let fields = |pane: &PluginPane| -> Vec<String> {
        pane.component_texts().iter().filter_map(|r| r.get("label").filter(|l| l.starts_with("Field ")).cloned()).collect()
    };
    // The gallery draws each sample twice (its wide and narrow rows), as WheelLuau does.
    assert_eq!(fields(&pane), ["Field a", "Field b", "Field c"].repeat(2));
    // The Button whose child Text reads `text`: walk() lists a Button just before its child.
    let button = |pane: &PluginPane, text: &str| -> String {
        let rows = pane.component_texts();
        let at = rows.iter().position(|r| r.get("text").map(String::as_str) == Some(text)).unwrap();
        rows[..at].iter().rev().find(|r| r.get("type").map(String::as_str) == Some("Button")).and_then(|r| r.get("id").cloned()).unwrap()
    };
    let add = button(&pane, "Add");
    assert!(pane.press(&add));
    assert!(pane_texts(&pane).iter().any(|t| t == "Count 1"));
    let reverse = button(&pane, "Reverse");
    assert!(pane.press(&reverse));
    assert_eq!(pane.error(), None);
    assert_eq!(fields(&pane), ["Field c", "Field b", "Field a"].repeat(2));
    assert_eq!(pane.perf.renders, 1);
}

// Computeds kept in a table their own functions read, and a node built inside the computed that holds it: both reach
// their own key in a weak table, which Luau never clears (its weak tables are not ephemerons).
const REMOUNTED: &str = r#"
local function rows() local t = {} for i = 1, 3000 do t[i] = { id = i, text = string.rep("x", 40) .. i } end return t end
local function init(p) return p or { n = ui.state(0) } end
local function view(s)
    local L = {}
    L.rows = ui.computed(function() s.n:get() return rows() end)
    L.count = ui.computed(function() return #L.rows:get() end)
    return ui.Column{
        ui.Text{ text = ui.computed(function() return tostring(L.count:get()) end) },
        ui.Button{ label = "x", child = ui.computed(function() return ui.Table{ sections = { { rows = L.rows:get() } } } end) },
    }
end
return { init = init, view = view }
"#;

#[test]
fn a_view_mounted_again_frees_the_one_before() {
    let mut rt = new(REMOUNTED);
    for _ in 0..60 {
        rt.view(&json!({})).unwrap();
    }
    // Each mount holds about 0.5 MB; one kept per mount would pass 25 MB.
    assert!(rt.memory_used() < 20 << 20, "{} bytes after 60 mounts", rt.memory_used());
}
