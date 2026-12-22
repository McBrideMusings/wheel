//! What a drag over a draw Canvas of 500 rounded rectangles with text costs per pointer event on the Mac's script path: `update`, the whole
//! `view` with its `draw`, the command list parsed and replayed into paints. Run it with
//! `cargo test -p wheel-luau --release --test canvas_perf -- --ignored --nocapture`; it fails over `LIMIT_MS` per event.

mod common;

use common::*;
use serde_json::{Value as Json, json};
use std::time::Instant;

/// The most one event may take, `update` and `view` and the replay together.
const LIMIT_MS: f64 = 4.0;
const SHAPES: usize = 500;
const EVENTS: usize = 120;

#[test]
#[ignore = "a measurement: run in release with --nocapture"]
fn a_drag_over_five_hundred_shapes_costs_under_the_limit_per_event() {
    let mut rt = new(&format!(
        r##"
        return {{
            init = function() return {{ x = 0, y = 0 }} end,
            update = function(state, msg) if msg.kind == "drag" then state.x += msg.dx state.y += msg.dy end end,
            view = function(state)
                return ui.Canvas{{ key = "c", height = 600, on_pointer = {{ type = "pointer" }}, draw = function(ctx, w, h)
                    ctx.font = "11px sans-serif"
                    for i = 0, {SHAPES} - 1 do
                        local x, y = (i % 25) * 38 + state.x, (i // 25) * 28 + state.y
                        ctx.fillStyle = "#3b64b8"
                        ctx:beginPath() ctx:roundRect(x, y, 34, 24, 4) ctx:fill()
                        ctx.fillStyle = "primary"
                        ctx:fillText("c" .. i, x + 4, y + 16)
                    end
                end }}
            end,
        }}
        "##
    ));
    rt.view(&Json::Null).unwrap();
    rt.set_canvas_size("c", 960., 600.);
    let mut per_event = vec![];
    let mut split = [0f64; 3];
    for i in 0..EVENTS {
        let start = Instant::now();
        rt.send(&json!({"type": "pointer", "kind": "drag", "x": i, "y": i, "button": 0, "dx": 1.0, "dy": 0.5})).unwrap();
        let sent = start.elapsed().as_secs_f64() * 1000.;
        let tree = rt.view(&Json::Null).unwrap();
        let viewed = start.elapsed().as_secs_f64() * 1000.;
        let list = match tree.props.get("commands") {
            Some(Json::Array(list)) => list.clone(),
            _ => vec![],
        };
        let paints = wheel_luau::canvas::replay(&wheel_luau::canvas::commands(&list));
        assert!(paints.len() >= SHAPES);
        let total = start.elapsed().as_secs_f64() * 1000.;
        split[0] += sent;
        split[1] += viewed - sent;
        split[2] += total - viewed;
        per_event.push(total);
    }
    println!("mean split: send {:.2} ms, view {:.2} ms, parse+replay {:.2} ms", split[0] / EVENTS as f64, split[1] / EVENTS as f64, split[2] / EVENTS as f64);
    per_event.sort_by(|a, b| a.total_cmp(b));
    let (median, worst) = (per_event[EVENTS / 2], per_event[EVENTS - 1]);
    println!("canvas drag, {SHAPES} shapes, {EVENTS} events: median {median:.2} ms, worst {worst:.2} ms per event (limit {LIMIT_MS} ms)");
    assert!(median < LIMIT_MS, "median {median:.2} ms is over {LIMIT_MS} ms");
}
