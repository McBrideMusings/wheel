//! Driving a plugin pane from outside, with no code in the plugin: `wheel pane observe|click|type|set`
//! read and act on the pane's view tree. [`PluginPane::observe`] lists the controls a person can reach
//! and [`PluginPane::plan`] says what an act on one of them does, which the client then runs as the
//! person's own press or edit would (`plugin_press`, `plugin_set`).

use std::collections::{HashMap, HashSet};

use serde_json::{Value as Json, json};

use crate::pane::PluginPane;
use crate::tree::{ViewNode, ancestors};

/// What a client's own view state hides from the tree: a plugin pane's tree holds every tab, every
/// closed sheet and every ViewThatFits choice, but a person reaches only what the client draws.
#[derive(Default)]
pub struct Shown {
    /// Each Tabs node's selected tab.
    pub tabs: HashMap<String, usize>,
    /// The Modal and Popover nodes opened by their trigger.
    pub open: HashSet<String>,
    /// The child each ViewThatFits chose at its last layout.
    pub fits: HashMap<String, usize>,
}

/// The last `observe`: its number and what each control read then, so an act can tell that the
/// control it names is no longer the one that was listed.
#[derive(Default)]
pub struct Observed {
    n: u64,
    seen: HashMap<String, String>,
}

/// What an act does to a control.
#[derive(Debug, PartialEq)]
pub enum Plan {
    /// Press node `id`: its `action` goes to the script.
    Press(String),
    /// Write the value to node `id`: its `on_change` goes to the script.
    Set(String, Json),
}

/// Why an act cannot run: `code` is one of `unknown_element`, `stale_snapshot`, `hidden`,
/// `disabled`, `not_clickable`, `not_settable`, `not_typable` or `bad_value`.
#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse<T>(code: &'static str, message: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal { code, message: message.into() })
}

/// The controls that hold a value a person edits.
fn is_toggle(component: &str) -> bool {
    matches!(component, "CheckBox" | "Toggle")
}

fn is_number(component: &str) -> bool {
    matches!(component, "Slider" | "Stepper")
}

fn off(node: &ViewNode) -> bool {
    node.modifiers().any(|m| m.get("disabled").and_then(Json::as_bool) == Some(true))
}

/// Whether a press does something: an `action` table, which may only copy.
fn pressable(node: &ViewNode) -> bool {
    !node.action("action").is_empty()
}

fn writable(node: &ViewNode) -> bool {
    !node.action("on_change").is_empty()
}

impl PluginPane {
    /// The text a person reads on node `n`: its `accessibilityLabel`, else its `title`, `label` or
    /// `text`, else the first text drawn inside it (a Button whose child is a Text).
    fn label_of(&self, n: &ViewNode, depth: usize) -> Option<String> {
        let own = n
            .modifiers()
            .find_map(|m| m.get("accessibilityLabel").and_then(Json::as_str))
            .or_else(|| ["title", "label", "text"].into_iter().find_map(|k| n.string(k)));
        if let Some(text) = own.filter(|t| !t.is_empty()) {
            return Some(text.to_owned());
        }
        if depth >= 8 {
            return None;
        }
        n.parts().into_iter().filter_map(|id| self.tree.node(id)).find_map(|c| self.label_of(c, depth + 1))
    }

    /// The ids of what `n` draws now: all its parts, except that a Tabs draws its selected tab, a
    /// ViewThatFits its chosen child, and a Modal or Popover that is closed only its trigger.
    fn drawn(&self, n: &ViewNode, shown: &Shown) -> Vec<String> {
        let parts: Vec<String> = n.parts().into_iter().map(str::to_owned).collect();
        match n.component.as_str() {
            "Tabs" if !parts.is_empty() => {
                let at = shown.tabs.get(&n.id).copied().unwrap_or(0).min(parts.len() - 1);
                return vec![parts[at].clone()];
            }
            "ViewThatFits" => {
                if let Some(&choice) = shown.fits.get(&n.id) {
                    return n.children.get(choice).map(|c| vec![c.id.clone()]).unwrap_or_default();
                }
            }
            "Modal" | "Popover" if !(shown.open.contains(&n.id) || n.bool("presented") == Some(true)) => {
                let has_trigger = n.bool("presented").is_none() && parts.len() >= 2;
                return parts.into_iter().take(usize::from(has_trigger)).collect();
            }
            _ => {}
        }
        // What a property holds (a Modal's `actions`, a Section's header) and a Table's rows.
        let mut all = parts;
        for r in n.embedded.values().chain(&n.rows) {
            if !all.contains(&r.id) {
                all.push(r.id.clone());
            }
        }
        all
    }

    /// The nodes a person can reach, in the order the view reads.
    fn reachable<'a>(&'a self, n: &'a ViewNode, shown: &Shown, depth: usize, out: &mut Vec<&'a ViewNode>) {
        if depth >= 64 {
            return;
        }
        out.push(n);
        for id in self.drawn(n, shown) {
            if let Some(child) = self.tree.node(&id) {
                self.reachable(child, shown, depth + 1, out);
            }
        }
    }

    fn signature(&self, n: &ViewNode) -> String {
        format!("{}|{}", n.component, self.label_of(n, 0).unwrap_or_default())
    }

    /// Whether node `n` or a view around it has `disabled = true`, as the drawing and the keys read it.
    fn disabled_in(&self, n: &ViewNode) -> bool {
        off(n) || ancestors(&n.id).filter_map(|a| self.tree.node(a)).any(off)
    }

    /// The controls of the view that a person can reach, in the order it reads, each as
    /// `{id, role, label, press, set, value?, checked?, disabled?}`, and every text it shows, as JSON:
    /// `{revision, elements, text}`. An `id` is `<observe number>:<the node's path>`: an act refuses
    /// it once a later observe numbered the list again, or once the control at that path is another.
    pub fn observe(&mut self, shown: &Shown) -> Json {
        let mut order = vec![];
        if let Some(root) = self.tree.root() {
            self.reachable(root, shown, 0, &mut order);
        }
        let n = self.observed.n + 1;
        let mut seen = HashMap::new();
        let mut elements = vec![];
        for node in order.into_iter().filter(|n| pressable(n) || writable(n)) {
            seen.insert(node.id.clone(), self.signature(node));
            let mut e = json!({
                "id": format!("{n}:{}", node.id), "role": node.component, "label": self.label_of(node, 0),
                "press": pressable(node), "set": writable(node),
            });
            if writable(node) {
                if is_toggle(&node.component) {
                    e["checked"] = node.value().and_then(Json::as_bool).unwrap_or(false).into();
                } else {
                    e["value"] = node.value().cloned().unwrap_or(Json::Null);
                }
            }
            if self.disabled_in(node) {
                e["disabled"] = true.into();
            }
            elements.push(e);
        }
        let text: Vec<String> = self.component_texts().into_iter().filter_map(|r| r.get("text").cloned()).collect();
        let reply = json!({"revision": self.tree.revision(), "elements": elements, "text": text});
        self.observed = Observed { n, seen };
        reply
    }

    /// The control `id` (`<observe number>:<path>`) names, if it is still the one observe listed.
    fn control(&self, id: &str, shown: &Shown) -> Result<&ViewNode, Refusal> {
        let Some((n, path)) = id.split_once(':').and_then(|(n, p)| Some((n.parse::<u64>().ok()?, p))) else {
            return refuse("unknown_element", format!("{id} is not an id from observe, <number>:<path>"));
        };
        if n != self.observed.n {
            return refuse("stale_snapshot", format!("{id} is from observe {n}, the latest is {}: observe again", self.observed.n));
        }
        let Some(node) = self.tree.node(path) else {
            return refuse("unknown_element", format!("the view has no control {path}: observe again"));
        };
        if self.observed.seen.get(path).is_none_or(|was| *was != self.signature(node)) {
            return refuse("stale_snapshot", format!("{path} is not the control observe listed: observe again"));
        }
        let mut order = vec![];
        if let Some(root) = self.tree.root() {
            self.reachable(root, shown, 0, &mut order);
        }
        if !order.iter().any(|r| r.id == node.id) {
            return refuse("hidden", format!("{path} is not shown now (another tab, a closed sheet): a person cannot reach it"));
        }
        Ok(node)
    }

    /// What `op` (`click`, `set` or `type`) with `arg` (`{id, text?}`) does.
    pub fn plan(&self, shown: &Shown, op: &str, arg: &Json) -> Result<Plan, Refusal> {
        let Some(id) = arg.get("id").and_then(Json::as_str) else { return refuse("unknown_element", "an id is required") };
        let n = self.control(id, shown)?;
        if self.disabled_in(n) {
            return refuse("disabled", format!("{id} is disabled"));
        }
        let text = arg.get("text").and_then(Json::as_str);
        match op {
            "click" if pressable(n) => Ok(Plan::Press(n.id.clone())),
            "click" if writable(n) && is_toggle(&n.component) => {
                let on = n.value().and_then(Json::as_bool).unwrap_or(false);
                Ok(Plan::Set(n.id.clone(), (!on).into()))
            }
            "click" => refuse("not_clickable", format!("{} {id} has no press action; set writes its value", n.component)),
            "set" if writable(n) => {
                let Some(text) = text else { return refuse("bad_value", "set needs text") };
                Ok(Plan::Set(n.id.clone(), Self::written(n, text)?))
            }
            "set" => refuse("not_settable", format!("{} {id} holds no value a person edits", n.component)),
            "type" if writable(n) && n.component == "TextField" => {
                let Some(text) = text else { return refuse("bad_value", "type needs text") };
                let held = n.value().and_then(Json::as_str).unwrap_or("");
                Ok(Plan::Set(n.id.clone(), json!(format!("{held}{text}"))))
            }
            "type" => refuse("not_typable", format!("{} {id} is not a text field; set writes its value", n.component)),
            other => refuse("not_clickable", format!("a plugin pane takes click, set and type, not {other}")),
        }
    }

    /// The value `text` writes to control `n`, as the control writes it: a number, a bool, a ChoicePicker's list of
    /// option values (comma separated for several), else the text.
    fn written(n: &ViewNode, text: &str) -> Result<Json, Refusal> {
        if is_number(&n.component) {
            return text.trim().parse::<f64>().map(|v| json!(v)).or_else(|_| refuse("bad_value", format!("{text:?} is not a number")));
        }
        if is_toggle(&n.component) {
            return match text.trim() {
                "true" | "on" | "yes" | "1" => Ok(json!(true)),
                "false" | "off" | "no" | "0" => Ok(json!(false)),
                _ => refuse("bad_value", format!("{text:?} is not true or false")),
            };
        }
        if n.component == "ChoicePicker" {
            let values: Vec<String> = n.props.get("options").and_then(Json::as_array).into_iter().flatten()
                .filter_map(|o| o.get("value")).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).collect();
            let picked: Vec<&str> = if n.string("variant") == Some("multipleSelection") { text.split(',').map(str::trim).filter(|t| !t.is_empty()).collect() } else { vec![text.trim()] };
            if let Some(bad) = picked.iter().find(|p| !values.iter().any(|v| v == *p)) {
                return refuse("bad_value", format!("{bad:?} is not one of the options: {}", values.join(", ")));
            }
            return Ok(json!(picked));
        }
        Ok(json!(text))
    }
}
