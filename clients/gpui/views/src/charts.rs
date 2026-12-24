//! A reply's charts: a ```chart block holds one JSON object with the page Chart component's props,
//! `mark` (bar, line, point or area; bar when absent) and `data` [{x, y, series}], and is drawn in
//! the code block's frame with gpui-component's plot layer, bars and areas stacked by series as
//! Swift Charts stacks them. A block that does not parse keeps its source with the reason under it.
//! `/state` lists every chart a reply drew under `chat_charts`, by agent.
use crate::chat::{Texts, code_frame};
use gpui::{ParentElement as _, Styled as _, div, px, rgb};
use serde_json::{Value, json};
pub use wheel_plugin_view::charts::*;
use wheel_gpui_core::racks;

/// The element a closed chart block in a reply draws (an open one, still streaming, stays code):
/// the chart in the code block's frame with a legend when it has named series, or the reason it
/// cannot be drawn, under which the caller draws the source as a code block.
pub fn chart_el(code: &str, texts: &mut Texts) -> Result<gpui::Div, String> {
    let parsed = texts.charts.spec(code);
    let nth = texts.chart;
    texts.chart += 1;
    let mut entry = json!({"row": texts.row, "block": nth, "drawn": false, "height": 0, "error": null});
    let el = match &*parsed {
        Ok(spec) => {
            if let (Value::Object(more), Some(e)) = (spec.json(), entry.as_object_mut()) {
                e.extend(more);
            }
            entry["drawn"] = json!(true);
            entry["height"] = json!(HEIGHT);
            let mut legend = div().flex().flex_wrap().gap_3().px_2().pb_2().text_xs().text_color(rgb(racks::TEXT_SECONDARY));
            for (si, s) in spec.series.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
                legend = legend.child(div().flex().items_center().gap_1().child(div().size(px(8.)).rounded_sm().bg(color(si, 1.))).child(s.clone()));
            }
            let body = div().flex().flex_col().child(div().p_2().h(px(HEIGHT)).w_full().child(ChartPlot { spec: spec.clone() })).child(legend);
            let frame = code_frame("chart", code.to_owned(), format!("copy-chart-{}-{nth}", texts.row), None, body, texts);
            Ok(texts.hidden(code, frame))
        }
        Err(error) => {
            entry["error"] = json!(error);
            Err(error.clone())
        }
    };
    texts.charts.shown.borrow_mut().entry(texts.agent.clone()).or_default().insert((texts.row, nth), entry);
    el
}
