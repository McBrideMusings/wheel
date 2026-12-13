//! `PluginPane::observe` and `PluginPane::plan`: what `wheel pane observe|click|type|set` read and do on any plugin pane.

use std::collections::HashMap;

use serde_json::{Value as Json, json};
use wheel_luau::drive::{Plan, Refusal};
use wheel_luau::pane::PluginPane;

// A pane shaped like the video player: tab buttons whose text is in a child Text, a field, a checkbox, a slider.
const SCRIPT: &str = r#"
return {
    init = function(previous) return previous or { mode = "play", name = "", loop = false, volume = 3 } end,
    update = function(state, msg)
        if msg.type == "mode" then state.mode = msg.value
        elseif msg.type == "name" then state.name = msg.value
        elseif msg.type == "loop" then state.loop = msg.value
        elseif msg.type == "volume" then state.volume = msg.value end
        return state
    end,
    view = function(state, data)
        return ui.VStack{
            ui.Text("Mode " .. state.mode),
            ui.HStack{
                ui.Button{ child = ui.Text("Play"), action = { type = "mode", value = "play" } },
                ui.Button{ child = ui.Text("x"), action = { type = "mode", value = "frames" },
                    modifiers = { { accessibilityLabel = "Frames" } } },
                ui.Button{ child = ui.Text("Compare"), action = { type = "mode", value = "compare" },
                    modifiers = { { disabled = true } } },
                ui.Button{ child = ui.Text("Inert") },
            },
            ui.TextField{ label = "Name", value = state.name, on_change = { type = "name" } },
            ui.CheckBox{ label = "Loop", value = state.loop, on_change = { type = "loop" } },
            ui.Slider{ key = "vol", min = 0, max = 10, value = state.volume, on_change = { type = "volume" } },
        }
    end,
}
"#;

fn make() -> PluginPane {
    let mut pane = PluginPane::new();
    pane.load(SCRIPT, HashMap::new(), "t.luau");
    assert_eq!(pane.error(), None);
    pane
}

fn id_of(pane: &PluginPane, label: &str) -> String {
    let seen = pane.observe();
    seen["elements"].as_array().unwrap().iter().find(|e| e["label"] == label).unwrap_or_else(|| panic!("no {label} in {seen}"))["id"].as_str().unwrap().to_owned()
}

fn id_of_role(pane: &PluginPane, role: &str) -> String {
    pane.observe()["elements"].as_array().unwrap().iter().find(|e| e["role"] == role).unwrap()["id"].as_str().unwrap().to_owned()
}

fn state(pane: &PluginPane) -> Json {
    serde_json::from_str(&pane.state_json()).unwrap()
}

fn plan(pane: &PluginPane, op: &str, id: &str, text: Option<&str>) -> Result<Plan, Refusal> {
    pane.plan(op, &json!({"id": id, "text": text}))
}

fn refused(r: Result<Plan, Refusal>) -> &'static str {
    r.unwrap_err().code
}

#[test]
fn observe_lists_every_control_with_the_text_a_person_reads() {
    let pane = make();
    let seen = pane.observe();
    let labels: Vec<(&str, &str)> = seen["elements"].as_array().unwrap().iter().map(|e| (e["role"].as_str().unwrap(), e["label"].as_str().unwrap_or(""))).collect();
    // The accessibilityLabel wins over the child Text; the inert Button (no action) is not a control.
    assert_eq!(labels, [("Button", "Play"), ("Button", "Frames"), ("Button", "Compare"), ("TextField", "Name"), ("CheckBox", "Loop"), ("Slider", "")]);
    assert_eq!(seen["text"][0], "Mode play");
    let compare = seen["elements"].as_array().unwrap().iter().find(|e| e["label"] == "Compare").unwrap();
    assert_eq!(compare["disabled"], true);
    let check = seen["elements"].as_array().unwrap().iter().find(|e| e["role"] == "CheckBox").unwrap();
    assert_eq!(check["checked"], false);
}

#[test]
fn clicking_the_frames_tab_reaches_the_script() {
    let mut pane = make();
    let frames = id_of(&pane, "Frames");
    assert_eq!(plan(&pane, "click", &frames, None), Ok(Plan::Press(frames.clone())));
    assert!(pane.press(&frames));
    assert_eq!(state(&pane)["mode"], "frames");
    assert_eq!(pane.observe()["text"][0], "Mode frames");
}

#[test]
fn set_and_type_write_a_control_and_a_checkbox_click_flips_it() {
    let mut pane = make();
    let (name, loop_, volume) = (id_of(&pane, "Name"), id_of(&pane, "Loop"), id_of_role(&pane, "Slider"));
    assert_eq!(plan(&pane, "set", &name, Some("ab")), Ok(Plan::Set(name.clone(), json!("ab"))));
    assert!(pane.set(&name, json!("ab")));
    // `type` appends to what the field holds.
    assert_eq!(plan(&pane, "type", &name, Some("cd")), Ok(Plan::Set(name.clone(), json!("abcd"))));
    assert_eq!(plan(&pane, "click", &loop_, None), Ok(Plan::Set(loop_.clone(), json!(true))));
    assert!(pane.set(&loop_, json!(true)));
    assert_eq!(plan(&pane, "click", &loop_, None), Ok(Plan::Set(loop_.clone(), json!(false))));
    assert_eq!(plan(&pane, "set", &volume, Some("7.5")), Ok(Plan::Set(volume.clone(), json!(7.5))));
    assert!(pane.set(&volume, json!(7.5)));
    let held = state(&pane);
    assert_eq!((held["name"].clone(), held["loop"].clone(), held["volume"].clone()), (json!("ab"), json!(true), json!(7.5)));
    assert_eq!(pane.observe()["elements"].as_array().unwrap().iter().find(|e| e["role"] == "CheckBox").unwrap()["checked"], true);
}

#[test]
fn an_act_that_cannot_run_says_why() {
    let pane = make();
    let (play, compare, name, loop_) = (id_of(&pane, "Play"), id_of(&pane, "Compare"), id_of(&pane, "Name"), id_of(&pane, "Loop"));
    assert_eq!(refused(plan(&pane, "click", "root/Nope0", None)), "unknown_element");
    assert_eq!(refused(plan(&pane, "click", &compare, None)), "disabled");
    assert_eq!(refused(plan(&pane, "click", &name, None)), "not_clickable");
    assert_eq!(refused(plan(&pane, "set", &play, Some("x"))), "not_settable");
    assert_eq!(refused(plan(&pane, "type", &loop_, Some("x"))), "not_typable");
    assert_eq!(refused(plan(&pane, "set", &loop_, Some("maybe"))), "bad_value");
    assert_eq!(refused(plan(&pane, "set", &name, None)), "bad_value");
    assert_eq!(pane.plan("click", &json!({})).unwrap_err().code, "unknown_element");
}
