//! Driving a plugin pane from outside, with no code in the plugin: `wheel pane observe|click|type|set`
//! read and act on the pane's view tree. [`PluginPane::observe`] lists the controls the view holds and
//! [`PluginPane::plan`] says what an act on one of them does, which the client then runs as the
//! person's own press or edit would (`plugin_press`, `plugin_set`).

use serde_json::{Value as Json, json};

use crate::pane::PluginPane;
use crate::tree::ViewNode;

/// What an act does to a control.
#[derive(Debug, PartialEq)]
pub enum Plan {
    /// Press node `id`: its `action` goes to the script.
    Press(String),
    /// Write the value to node `id`: its `on_change` goes to the script.
    Set(String, Json),
}

/// Why an act cannot run: `code` is one of `unknown_element`, `disabled`, `not_clickable`,
/// `not_settable`, `not_typable` or `bad_value`.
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

fn disabled(node: &ViewNode) -> bool {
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

    /// `n` and what it draws, in the order the view reads: a node, then its parts.
    fn in_order<'a>(&'a self, n: &'a ViewNode, depth: usize, out: &mut Vec<&'a ViewNode>) {
        if depth >= 64 {
            return;
        }
        out.push(n);
        for part in n.parts() {
            if let Some(child) = self.tree.node(part) {
                self.in_order(child, depth + 1, out);
            }
        }
    }

    /// The controls of the view, in the order it reads, each as `{id, role, label, press, set, value?, checked?, disabled?}`,
    /// and every text it shows, as JSON: `{revision, elements, text}`. An `id` is the node's path,
    /// which stays the same while the node stays in the view.
    pub fn observe(&self) -> Json {
        let mut elements = vec![];
        let mut order = vec![];
        if let Some(root) = self.tree.root() {
            self.in_order(root, 0, &mut order);
        }
        for n in order.into_iter().filter(|n| pressable(n) || writable(n)) {
            let mut e = json!({
                "id": n.id, "role": n.component, "label": self.label_of(n, 0),
                "press": pressable(n), "set": writable(n),
            });
            if writable(n) {
                if is_toggle(&n.component) {
                    e["checked"] = n.value().and_then(Json::as_bool).unwrap_or(false).into();
                } else {
                    e["value"] = n.value().cloned().unwrap_or(Json::Null);
                }
            }
            if disabled(n) {
                e["disabled"] = true.into();
            }
            elements.push(e);
        }
        let text: Vec<String> = self.component_texts().into_iter().filter_map(|r| r.get("text").cloned()).collect();
        json!({"revision": self.tree.revision(), "elements": elements, "text": text})
    }

    fn control(&self, id: &str) -> Result<&ViewNode, Refusal> {
        match self.tree.node(id) {
            Some(n) => Ok(n),
            None => refuse("unknown_element", format!("the view has no control {id}; observe lists them")),
        }
    }

    /// What `op` (`click`, `set` or `type`) with `arg` (`{id, text?}`) does.
    pub fn plan(&self, op: &str, arg: &Json) -> Result<Plan, Refusal> {
        let Some(id) = arg.get("id").and_then(Json::as_str) else { return refuse("unknown_element", "an id is required") };
        let n = self.control(id)?;
        if disabled(n) {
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
                let value = if is_number(&n.component) {
                    match text.trim().parse::<f64>() {
                        Ok(v) => json!(v),
                        Err(_) => return refuse("bad_value", format!("{text:?} is not a number")),
                    }
                } else if is_toggle(&n.component) {
                    match text.trim() {
                        "true" | "on" | "yes" | "1" => json!(true),
                        "false" | "off" | "no" | "0" => json!(false),
                        _ => return refuse("bad_value", format!("{text:?} is not true or false")),
                    }
                } else {
                    json!(text)
                };
                Ok(Plan::Set(n.id.clone(), value))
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
}
