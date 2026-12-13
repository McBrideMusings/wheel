//! `PluginPane::observe` and `PluginPane::plan`: what `wheel pane observe|click|type|set` read and do on any plugin pane.

use std::collections::HashMap;

use serde_json::{Value as Json, json};
use wheel_luau::drive::{Plan, Refusal, Shown};
use wheel_luau::pane::PluginPane;

// A pane shaped like the video player: tab buttons whose text is in a child Text, a field, a checkbox, a slider, a picker.
const SCRIPT: &str = r#"
return {
    init = function(previous) return previous or { mode = "play", name = "", loop = false, volume = 3, quality = { "low" }, rows = { "a", "b", "c" } } end,
    update = function(state, msg)
        if msg.type == "mode" then state.mode = msg.value
        elseif msg.type == "name" then state.name = msg.value
        elseif msg.type == "loop" then state.loop = msg.value
        elseif msg.type == "volume" then state.volume = msg.value
        elseif msg.type == "quality" then state.quality = msg.value
        elseif msg.type == "drop" then table.remove(state.rows, 1) end
        return state
    end,
    view = function(state, data)
        local rows = {}
        for _, r in ipairs(state.rows) do
            rows[#rows + 1] = ui.Button{ child = ui.Text("Delete " .. r), action = { type = "drop", row = r } }
        end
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
            ui.HStack{
                ui.Button{ child = ui.Text("Locked"), action = { type = "mode", value = "locked" } },
                modifiers = { { disabled = true } },
            },
            ui.TextField{ label = "Name", value = state.name, on_change = { type = "name" } },
            ui.CheckBox{ label = "Loop", value = state.loop, on_change = { type = "loop" } },
            ui.Slider{ key = "vol", min = 0, max = 10, value = state.volume, on_change = { type = "volume" } },
            ui.ChoicePicker{ label = "Quality", value = state.quality, variant = "mutuallyExclusive",
                options = { { label = "Low", value = "low" }, { label = "High", value = "high" } }, on_change = { type = "quality" } },
            ui.Modal{
                ui.Button{ child = ui.Text("Open"), action = { type = "mode", value = "open" } },
                ui.Button{ child = ui.Text("Confirm"), action = { type = "mode", value = "confirm" } },
            },
            ui.VStack(rows),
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

/// One observe: every control's id by its label (a Slider by its role).
fn ids(pane: &mut PluginPane, shown: &Shown) -> HashMap<String, String> {
    let seen = pane.observe(shown);
    seen["elements"].as_array().unwrap().iter().map(|e| (e["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(e["role"].as_str().unwrap()).to_owned(), e["id"].as_str().unwrap().to_owned())).collect()
}

fn path(id: &str) -> String {
    id.split_once(':').unwrap().1.to_owned()
}

fn state(pane: &PluginPane) -> Json {
    serde_json::from_str(&pane.state_json()).unwrap()
}

fn plan(pane: &PluginPane, op: &str, id: &str, text: Option<&str>) -> Result<Plan, Refusal> {
    pane.plan(&Shown::default(), op, &json!({"id": id, "text": text}))
}

fn code(r: Result<Plan, Refusal>) -> &'static str {
    r.unwrap_err().code
}

#[test]
fn observe_lists_every_control_a_person_reaches_with_the_text_they_read() {
    let mut pane = make();
    let seen = pane.observe(&Shown::default());
    let els = seen["elements"].as_array().unwrap();
    let labels: Vec<(&str, &str)> = els.iter().map(|e| (e["role"].as_str().unwrap(), e["label"].as_str().unwrap_or(""))).collect();
    // The accessibilityLabel wins over the child Text; the inert Button (no action) is not a control; a closed Modal shows only its trigger.
    assert_eq!(
        labels,
        [
            ("Button", "Play"), ("Button", "Frames"), ("Button", "Compare"), ("Button", "Locked"), ("TextField", "Name"), ("CheckBox", "Loop"),
            ("Slider", ""), ("ChoicePicker", "Quality"), ("Button", "Open"), ("Button", "Delete a"), ("Button", "Delete b"), ("Button", "Delete c"),
        ]
    );
    assert_eq!(seen["text"][0], "Mode play");
    let by = |label: &str| els.iter().find(|e| e["label"] == label).unwrap();
    // A control is disabled by its own modifier or by a view around it.
    assert_eq!(by("Compare")["disabled"], true);
    assert_eq!(by("Locked")["disabled"], true);
    assert!(by("Play").get("disabled").is_none());
    assert_eq!(by("Loop")["checked"], false);
}

#[test]
fn clicking_the_frames_tab_reaches_the_script() {
    let mut pane = make();
    let frames = ids(&mut pane, &Shown::default())["Frames"].clone();
    assert_eq!(plan(&pane, "click", &frames, None), Ok(Plan::Press(path(&frames))));
    assert!(pane.press(&path(&frames)));
    assert_eq!(state(&pane)["mode"], "frames");
    assert_eq!(pane.observe(&Shown::default())["text"][0], "Mode frames");
}

#[test]
fn set_and_type_write_a_control_and_a_checkbox_click_flips_it() {
    let mut pane = make();
    let i = ids(&mut pane, &Shown::default());
    let (name, loop_, volume, quality) = (&i["Name"], &i["Loop"], &i["Slider"], &i["Quality"]);
    assert_eq!(plan(&pane, "set", name, Some("ab")), Ok(Plan::Set(path(name), json!("ab"))));
    assert!(pane.set(&path(name), json!("ab")));
    assert_eq!(plan(&pane, "type", name, Some("cd")), Ok(Plan::Set(path(name), json!("abcd"))));
    assert_eq!(plan(&pane, "click", loop_, None), Ok(Plan::Set(path(loop_), json!(true))));
    assert!(pane.set(&path(loop_), json!(true)));
    assert_eq!(plan(&pane, "set", volume, Some("7.5")), Ok(Plan::Set(path(volume), json!(7.5))));
    assert!(pane.set(&path(volume), json!(7.5)));
    // A ChoicePicker holds a list of option values.
    assert_eq!(plan(&pane, "set", quality, Some("high")), Ok(Plan::Set(path(quality), json!(["high"]))));
    assert!(pane.set(&path(quality), json!(["high"])));
    let held = state(&pane);
    assert_eq!((&held["name"], &held["loop"], &held["volume"], &held["quality"]), (&json!("ab"), &json!(true), &json!(7.5), &json!(["high"])));
    let again = ids(&mut pane, &Shown::default());
    // Clicking the checked box flips it back.
    assert_eq!(plan(&pane, "click", &again["Loop"], None), Ok(Plan::Set(path(&again["Loop"]), json!(false))));
}

#[test]
fn an_act_that_cannot_run_says_why() {
    let mut pane = make();
    let i = ids(&mut pane, &Shown::default());
    let n = i["Play"].split_once(':').unwrap().0.to_owned();
    assert_eq!(code(plan(&pane, "click", &format!("{n}:root/Nope0"), None)), "unknown_element");
    assert_eq!(code(plan(&pane, "click", "root/Button0", None)), "unknown_element");
    assert_eq!(code(plan(&pane, "click", &i["Compare"], None)), "disabled");
    assert_eq!(code(plan(&pane, "click", &i["Locked"], None)), "disabled");
    assert_eq!(code(plan(&pane, "click", &i["Name"], None)), "not_clickable");
    assert_eq!(code(plan(&pane, "set", &i["Play"], Some("x"))), "not_settable");
    assert_eq!(code(plan(&pane, "type", &i["Loop"], Some("x"))), "not_typable");
    assert_eq!(code(plan(&pane, "set", &i["Loop"], Some("maybe"))), "bad_value");
    assert_eq!(code(plan(&pane, "set", &i["Name"], None)), "bad_value");
    assert_eq!(code(plan(&pane, "set", &i["Quality"], Some("ultra"))), "bad_value");
    assert_eq!(pane.plan(&Shown::default(), "click", &json!({})).unwrap_err().code, "unknown_element");
}

#[test]
fn an_id_from_an_earlier_observe_or_for_a_changed_control_is_stale() {
    let mut pane = make();
    let first = ids(&mut pane, &Shown::default());
    // A later observe numbers the list again.
    let second = ids(&mut pane, &Shown::default());
    assert_eq!(code(plan(&pane, "click", &first["Delete b"], None)), "stale_snapshot");
    // Pressing "Delete a" removes the row: the node at that path now reads another label.
    assert!(pane.press(&path(&second["Delete a"])));
    assert_eq!(code(plan(&pane, "click", &second["Delete a"], None)), "stale_snapshot");
}

#[test]
fn a_part_the_client_does_not_draw_cannot_be_reached() {
    let mut pane = make();
    let closed = Shown::default();
    let i = ids(&mut pane, &closed);
    assert!(!i.contains_key("Confirm"));
    // The Modal is the Open button's parent.
    let modal = path(&i["Open"]).rsplit_once('/').unwrap().0.to_owned();
    let mut open = Shown::default();
    open.open.insert(modal);
    let i = ids(&mut pane, &open);
    let confirm = i["Confirm"].clone();
    assert_eq!(pane.plan(&open, "click", &json!({"id": confirm})), Ok(Plan::Press(path(&confirm))));
    // The same id, once the client shows the Modal closed, is hidden.
    assert_eq!(pane.plan(&closed, "click", &json!({"id": confirm})).unwrap_err().code, "hidden");
}
