//! A reply's charts: a ```chart block holds one JSON object with the page Chart component's props,
//! `mark` (bar, line, point or area; bar when absent) and `data` [{x, y, series}], and is drawn in
//! the code block's frame with gpui-component's plot layer, bars and areas stacked by series as
//! Swift Charts stacks them. A block that does not parse keeps its source with the reason under it.
//! `/state` lists every chart a reply drew under `chat_charts`, by agent.
use super::*;
pub use wheel_plugin_view::charts::*;
use serde_json::{Value, json};

/// The element a closed chart block in a reply draws (an open one, still streaming, stays code):
/// the chart in the code block's frame with a legend when it has named series, or the reason it
/// cannot be drawn, under which the caller draws the source as a code block.
pub(super) fn chart_el(code: &str, texts: &mut Texts, cx: &mut Context<Client>) -> Result<gpui::Div, String> {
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
            let copied = code.to_owned();
            let id = format!("copy-chart-{}-{nth}", texts.row);
            let mut legend = div().flex().flex_wrap().gap_3().px_2().pb_2().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY));
            for (si, s) in spec.series.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
                legend = legend.child(div().flex().items_center().gap_1().child(div().size(px(8.)).rounded_sm().bg(color(si, 1.))).child(s.clone()));
            }
            Ok(div().rounded_sm().bg(rgb(CODE_BG)).border_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).flex().flex_col().overflow_hidden()
                .child(div().h(px(20.)).px_2().flex().items_center().justify_between().bg(rgb(CODE_HEADER)).text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY))
                    .child("chart")
                    .child(div().id(gpui::ElementId::Name(id.into())).px_1().rounded_sm().cursor_pointer().bg(rgb(crate::racks::SURFACE_RAISED)).child("Copy")
                        .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            cx.stop_propagation();
                        }))))
                .child(div().p_2().h(px(HEIGHT)).w_full().child(ChartPlot { spec: spec.clone() }))
                .child(legend))
        }
        Err(error) => {
            entry["error"] = json!(error);
            Err(error.clone())
        }
    };
    texts.charts.shown.borrow_mut().entry(texts.agent.clone()).or_default().insert((texts.row, nth), entry);
    el
}
