//! A reply's chart block drawn in the code block's frame, with its legend, or the reason it cannot
//! be drawn, under which the caller shows its source.
use crate::chat::{Texts, code_frame};
use gpui::{ParentElement as _, Styled as _, div, px, rgb};
use serde_json::{Value, json};
pub use wheel_plugin_view::charts::*;
use wheel_gpui_core::racks;

/// The element a closed chart block in a reply draws (an open one, still streaming, stays code).
pub fn chart_el(code: &str, texts: &mut Texts) -> Result<gpui::Div, String> {
    let parsed = texts.charts.chart(code);
    let nth = texts.chart;
    texts.chart += 1;
    let mut entry = json!({"row": texts.row, "block": nth, "drawn": false, "height": 0, "error": null});
    let el = match parsed {
        Ok(chart) => {
            if let (Value::Object(more), Some(e)) = (chart.json(), entry.as_object_mut()) {
                e.extend(more);
            }
            entry["drawn"] = json!(true);
            entry["height"] = json!(chart.height());
            let mut legend = div().flex().flex_wrap().gap_3().px_2().pb_2().text_xs().text_color(rgb(racks::TEXT_SECONDARY));
            for entry in &chart.measured.legend {
                legend = legend.child(div().flex().items_center().gap_1().child(div().size(px(8.)).rounded_sm().bg(color(entry.color))).child(entry.name.clone()));
            }
            let body = div().flex().flex_col().child(div().m_2().h(px(chart.height())).child(ChartPlot { chart: chart.clone() })).child(legend);
            let frame = code_frame("chart", code.to_owned(), format!("copy-chart-{}-{nth}", texts.row), None, body, texts);
            Ok(texts.hidden(code, frame))
        }
        Err(error) => {
            entry["error"] = json!(error.clone());
            Err(error)
        }
    };
    texts.charts.shown.borrow_mut().entry(texts.agent.clone()).or_default().insert((texts.row, nth), entry);
    el
}
