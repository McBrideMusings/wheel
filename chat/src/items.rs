//! What an agent pane's footer and the usage strip are drawn from (ADR-0035): a list of items.
//! Wheel builds the default lists in [`crate::status_line`]; a plugin's feed prints the same
//! shape as `{"items": [...]}`. Each app draws them with its own controls.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// What pressing an item does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemPress {
    /// Open a web address.
    Open { url: String },
    /// Show a folder or file on wheeld's machine.
    Reveal { path: String },
    Copy { text: String },
    /// Run one of the plugin's actions.
    Action {
        action: String,
        #[serde(default)]
        args: HashMap<String, String>,
    },
    /// Read every login's usage now.
    RefreshUsage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ItemAlign {
    Leading,
    Trailing,
}

/// What one item draws. A colour is `primary`, `secondary`, `green`, `orange`, `red`, `blue` or
/// `#rrggbb`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemBody {
    Text {
        #[serde(default)]
        text: String,
        /// An SF Symbol name, drawn before the text.
        #[serde(default)]
        icon: Option<String>,
        #[serde(default)]
        color: Option<String>,
        /// Point size; the place's own when absent.
        #[serde(default)]
        size: Option<f64>,
        #[serde(default)]
        align: Option<ItemAlign>,
    },
    Row {
        items: Vec<Item>,
        #[serde(default)]
        gap: Option<f64>,
    },
    Column {
        items: Vec<Item>,
        #[serde(default)]
        gap: Option<f64>,
    },
    /// Rows of cells; each column is as wide as its widest cell.
    Grid {
        rows: Vec<Vec<Item>>,
        #[serde(default)]
        gap: Option<f64>,
    },
    /// A meter: `fill` and `tick` are shares of its width, 0 to 1.
    Bar {
        fill: f64,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        tick: Option<f64>,
    },
    /// A thin upright line between items.
    Divider,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Item {
    /// Names the item to the state query and to a press from a check.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tooltip: Option<String>,
    #[serde(default)]
    pub press: Option<ItemPress>,
    /// Drawn however narrow the line is; the others drop from the end.
    #[serde(default)]
    pub keep: bool,
    /// Points it is at least this wide, so what follows does not move as it changes.
    #[serde(default)]
    pub width: Option<f64>,
    /// Points of space on its left and on its right.
    #[serde(default)]
    pub pad: Option<f64>,
    #[serde(flatten)]
    pub body: ItemBody,
}

impl Item {
    pub fn new(id: impl Into<String>, body: ItemBody) -> Self {
        Self { id: id.into(), tooltip: None, press: None, keep: false, width: None, pad: None, body }
    }

    pub fn text(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self::new(id, ItemBody::Text { text: text.into(), icon: None, color: None, size: None, align: None })
    }

    pub fn icon(mut self, name: &str) -> Self {
        if let ItemBody::Text { icon, .. } = &mut self.body {
            *icon = Some(name.to_owned());
        }
        self
    }

    pub fn color(mut self, named: &str) -> Self {
        if let ItemBody::Text { color, .. } = &mut self.body {
            *color = Some(named.to_owned());
        }
        self
    }

    pub fn size(mut self, points: f64) -> Self {
        if let ItemBody::Text { size, .. } = &mut self.body {
            *size = Some(points);
        }
        self
    }

    pub fn trailing(mut self) -> Self {
        if let ItemBody::Text { align, .. } = &mut self.body {
            *align = Some(ItemAlign::Trailing);
        }
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    pub fn press(mut self, press: ItemPress) -> Self {
        self.press = Some(press);
        self
    }

    pub fn width(mut self, points: f64) -> Self {
        self.width = Some(points);
        self
    }

    pub fn pad(mut self, points: f64) -> Self {
        self.pad = Some(points);
        self
    }

    pub fn keep(mut self) -> Self {
        self.keep = true;
        self
    }
}

#[derive(Deserialize)]
struct Document {
    items: Vec<Item>,
}

/// The items of a plugin's document. One that does not parse draws as one item saying why, so
/// the person sees it where the items would be.
#[uniffi::export]
pub fn parse_items(json: &str) -> Vec<Item> {
    match serde_json::from_str::<Document>(json) {
        Ok(mut document) => {
            name(&mut document.items, "item");
            document.items
        }
        Err(e) => vec![Item::text("error", format!("items: {e}")).color("orange").keep()],
    }
}

/// An item that can be pointed at and has no `id` is named by where it sits, so no two controls
/// share one.
fn name(items: &mut [Item], at: &str) {
    for (i, item) in items.iter_mut().enumerate() {
        let at = format!("{at}.{i}");
        match &mut item.body {
            ItemBody::Row { items, .. } | ItemBody::Column { items, .. } => name(items, &at),
            ItemBody::Grid { rows, .. } => rows.iter_mut().enumerate().for_each(|(r, row)| name(row, &format!("{at}.{r}"))),
            _ => {}
        }
        if item.id.is_empty() && (item.press.is_some() || item.tooltip.is_some()) {
            item.id = at;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugins_document_reads_as_items_and_a_bad_one_says_why() {
        let items = parse_items(r##"{"items":[{"type":"text","id":"repo","text":"wheel","icon":"book.closed","press":{"type":"open","url":"https://x"}},
            {"type":"row","items":[{"type":"bar","fill":0.4,"color":"#ff0000"},{"type":"divider"}]}]}"##);
        assert_eq!(items[0], Item::text("repo", "wheel").icon("book.closed").press(ItemPress::Open { url: "https://x".into() }));
        let ItemBody::Row { items: inner, .. } = &items[1].body else { panic!("{items:?}") };
        assert_eq!(inner[0].body, ItemBody::Bar { fill: 0.4, color: Some("#ff0000".into()), tick: None });
        assert_eq!(inner[1].body, ItemBody::Divider);
        let bad = parse_items(r#"{"items":[{"type":"nope"}]}"#);
        assert_eq!(bad.len(), 1);
        assert!(matches!(&bad[0].body, ItemBody::Text { text, .. } if text.starts_with("items: ")), "{bad:?}");
    }

    #[test]
    fn controls_without_an_id_are_told_apart() {
        let items = parse_items(r#"{"items":[{"type":"text","text":"a","tooltip":"A"},{"type":"row","items":[{"type":"text","text":"b","tooltip":"B"}]}]}"#);
        let ItemBody::Row { items: inner, .. } = &items[1].body else { panic!("{items:?}") };
        assert_eq!((items[0].id.as_str(), inner[0].id.as_str()), ("item.0", "item.1.0"));
    }
}
