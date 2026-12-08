//! `wheel pane shot` of a pane no window draws: in a space no window shows, in the tray, or in a
//! window parked on another wheeld. The app opens a window that is never shown and never key,
//! whose client draws that one pane alone at the size it last had, cuts its picture once the pane
//! has loaded, answers wheeld and closes. That client reports no view, offers to render nothing,
//! sizes no terminal and answers no program's query, so nothing a person sees or a program reads
//! changes.
use super::*;
use std::time::{Duration, Instant};

/// A pane a client draws alone, in a window nobody sees.
pub struct Solo {
    pub pane: String,
    /// The pane's size in window points, its title row included.
    pub size: (f32, f32),
}

/// The size of a pane no window has drawn and no grid places: the tray's.
const DEFAULT_SIZE: (f32, f32) = (960., 640.);
/// How long the pane has to load before it is drawn as it is: inside wheeld's 15 s for an answer.
const LOAD_WAIT: Duration = Duration::from_secs(10);

impl Client {
    /// Make this client draw `pane` alone, `size` big, keeping the window silent toward wheeld.
    pub fn start_solo(&mut self, pane: &str, size: (f32, f32)) {
        self.solo = Some(Solo { pane: pane.to_owned(), size });
        self.win.sidebar_open = false;
        self.win.mode = "spaces".into();
    }
    pub fn is_solo(&self) -> bool {
        self.solo.is_some()
    }
    /// The leaf drawn alone, wherever its space holds it: grid, card or tray.
    pub(super) fn solo_leaf(&self) -> Option<&Leaf> {
        let pane = &self.solo.as_ref()?.pane;
        self.spaces.iter().flat_map(|s| s.all()).find(|l| &l.id == pane)
    }
    /// A layout arrived: the space shown is the one holding the pane, placed in a window or not.
    pub(super) fn solo_follow(&mut self) {
        let Some(pane) = self.solo.as_ref().map(|s| s.pane.clone()) else { return };
        if let Some(space) = self.spaces.iter().find(|s| s.all().any(|l| l.id == pane)) {
            self.space_id = Some(space.id.clone());
        }
    }
    /// The one layer drawn alone: the pane at the grid's top left, at its own size.
    pub(super) fn solo_layers(&self) -> Vec<Layer> {
        let (Some(solo), Some(leaf)) = (&self.solo, self.solo_leaf()) else { return vec![] };
        let area = self.grid_area();
        let rect = Rect { x: area.x, y: area.y, w: solo.size.0, h: solo.size.1 };
        vec![Layer { card: None, leaves: vec![Placed { leaf: leaf.clone(), rect }], dividers: vec![] }]
    }
    /// The window size that holds the pane: the grid's inset beside it, the title row above and the
    /// bottom row below (`grid_area` with the sidebar closed).
    fn solo_viewport(&self) -> Option<(f32, f32)> {
        let solo = self.solo.as_ref()?;
        let inset = crate::racks::desktop::PANE_GAP;
        Some(((solo.size.0 + 2. * inset).ceil(), (solo.size.1 + HEADER + BOTTOM).ceil()))
    }
    /// wheeld attached a term at `cols` x `rows`: the term drawn alone takes that grid, never sending
    /// it, and the pane grows or shrinks to hold it.
    pub(super) fn solo_term_attached(&mut self, term: &str, cols: u16, rows: u16) {
        let Some(pane) = self.solo.as_ref().map(|s| s.pane.clone()) else { return };
        let Some(p) = self.terms.panes.get(&pane).filter(|p| p.term == term) else { return };
        let cell = p.cell;
        if let Some(model) = self.terms.models.get_mut(term) {
            // The resize it would send is dropped: only a window the person sees sizes a term.
            let _ = model.resize(cols, rows, cell);
        }
        let w = (f64::from(cols) * cell.width + 2. * wheel_gpui_core::terminal::PADDING_X).ceil() as f32 + 2.;
        let h = (f64::from(rows) * cell.height + 2. * wheel_gpui_core::terminal::PADDING_Y).ceil() as f32 + TITLE + 2.;
        if let Some(solo) = &mut self.solo {
            solo.size = (w, h);
        }
    }
    /// What the pane drawn alone still waits for before its picture is what it shows; None once it
    /// has loaded. Err when it cannot be drawn at all.
    fn solo_waiting(&self) -> Result<Option<String>, String> {
        let Some(solo) = &self.solo else { return Err("no pane to draw".into()) };
        if self.link != Link::Up || self.awaiting_layout || self.spaces.is_empty() {
            return Ok(Some("wheeld's layout".into()));
        }
        let Some(leaf) = self.solo_leaf() else { return Err(format!("no pane {}", solo.pane)) };
        if !self.drawn_now.contains(&leaf.id) {
            return Ok(Some("its first frame".into()));
        }
        let waiting = match leaf.kind.as_str() {
            "terminal" => {
                let model = leaf.term.as_ref().and_then(|t| self.terms.models.get(t));
                (!model.is_some_and(|m| m.replayed())).then(|| "its terminal's screen".to_owned())
            }
            "plugin" => (!self.plugins.get(&leaf.id).is_some_and(|h| h.settled())).then(|| "its script and feeds".to_owned()),
            "agent" if self.agent_view_shown(&leaf.id) => (!self.plugins.get(&leaf.id).is_some_and(|h| h.settled())).then(|| "its view's script and feeds".to_owned()),
            "agent" => leaf.agent.as_ref().filter(|a| !self.transcripts.get(*a).is_some_and(|t| t.attaches > 0)).map(|_| "its conversation".to_owned()),
            "web" | "browser" => {
                let page = &self.native.status()["panes"][leaf.id.as_str()];
                let loaded = page["loads"].as_array().is_some_and(|l| !l.is_empty()) && page["loading"] != true;
                (!loaded).then(|| "its page".to_owned())
            }
            _ => None,
        };
        Ok(waiting)
    }
}

/// wheeld asked for a picture of `pane` (render `id`) and no window of `drawer`'s app draws it:
/// draw it alone in a window nobody sees and answer through `drawer`, which the connection's
/// router waits on for this `id`.
pub fn draw_alone(cx: &mut App, drawer: gpui::Entity<Client>, id: u64, pane: String, full: bool) {
    let refuse = |cx: &mut App, message: String| {
        drawer.update(cx, |c, _| {
            c.log(format!("pane {pane}: shot {id} refused: {message}"));
            c.send(&ClientMsg::RenderRefused { id, message });
        });
    };
    let (endpoint, server) = {
        let c = drawer.read(cx);
        (c.endpoint.clone(), c.server().to_owned())
    };
    let size = last_size(cx, &server, &pane).unwrap_or_else(|| drawer.read(cx).layout_size(&pane));
    drawer.update(cx, |c, _| c.log(format!("pane {pane}: shot {id} drawn alone at {}x{}", size.0, size.1)));
    let (send, incoming) = crate::connection(&endpoint).subscribe();
    let window_id = format!("gpui-{}-alone-{id}", std::process::id());
    let bounds = Bounds { origin: gpui::point(px(0.), px(0.)), size: gpui::size(px(size.0 + 32.), px(size.1 + HEADER + BOTTOM)) };
    let opened = ClientWindow::open(
        cx,
        gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            focus: false,
            show: false,
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: None }),
            ..Default::default()
        },
        |_, cx| crate::new_client(cx, window_id, send, endpoint, None, None, true, |c| c.start_solo(&pane, size)),
    );
    let window = match opened {
        Ok(window) => window,
        Err(e) => return refuse(cx, format!("no window to draw it in ({e})")),
    };
    let client = match window.shown(cx) {
        Ok(client) => client,
        Err(e) => return refuse(cx, format!("no window to draw it in ({e})")),
    };
    if let Err(e) = crate::attach_host(cx, window, client.clone(), true) {
        let _ = window.update(cx, |_, w, _| w.remove_window());
        return refuse(cx, format!("no pane host to draw it in ({e})"));
    }
    crate::pump(cx, window, client.clone(), incoming);
    // Every change the client makes wakes the drawing: a never-shown window draws no frame of its own.
    let (wake, mut woken) = futures::channel::mpsc::unbounded::<()>();
    let on_change = wake.clone();
    let watch = cx.observe(&client, move |_, _| {
        let _ = on_change.unbounded_send(());
    });
    let on_bounds = wake.clone();
    let _ = window.update(cx, |_, window, cx| {
        cx.observe_window_bounds(window, move |_, _, _| {
            let _ = on_bounds.unbounded_send(());
        })
        .detach();
    });
    let any: gpui::AnyWindowHandle = window.into();
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let timer = cx.background_executor().timer(LOAD_WAIT);
        let deadline = wake.clone();
        cx.background_executor().spawn(async move {
            timer.await;
            let _ = deadline.unbounded_send(());
        }).detach();
        let _ = wake.unbounded_send(());
        let result: Result<Vec<u8>, String> = loop {
            if futures::StreamExt::next(&mut woken).await.is_none() {
                break Err("the drawing stopped".into());
            }
            while woken.try_recv().is_ok() {}
            // Draw, size the window to the pane, and read what the pane still waits for.
            let state = any.update(cx, |_, window, cx| {
                window.draw(cx).clear();
                client.update(cx, |c, _| {
                    let waiting = c.solo_waiting()?;
                    if let Some((w, h)) = c.solo_viewport() {
                        let now = window.viewport_size();
                        if (f32::from(now.width) - w).abs() > 0.5 || (f32::from(now.height) - h).abs() > 0.5 {
                            // AppKit applies it later; its bounds change wakes the drawing again.
                            window.resize(gpui::size(px(w), px(h)));
                            return Ok(Some("the window's size".to_owned()));
                        }
                    }
                    Ok(waiting)
                })
            });
            match state {
                Err(e) => break Err(format!("the window closed ({e})")),
                Ok(Err(message)) => break Err(message),
                Ok(Ok(Some(_))) if started.elapsed() < LOAD_WAIT => {}
                // Loaded, or out of time: what it draws now is the picture.
                Ok(Ok(rest)) => {
                    if let Some(what) = rest {
                        drawer.update(cx, |c, _| c.log(format!("pane {pane}: drawn alone while still waiting for {what} after {}s", LOAD_WAIT.as_secs())));
                    }
                    break picture(&client, any, &pane, full, cx).await;
                }
            }
        };
        drop(watch);
        drawer.update(cx, |c, _| {
            match &result {
                Ok(png) => c.log(format!("pane {pane}: shot {id} drawn alone, {} bytes, in {} ms", png.len(), started.elapsed().as_millis())),
                Err(message) => c.log(format!("pane {pane}: shot {id} refused: {message}")),
            }
            c.answer_render(id, result);
        });
        let _ = any.update(cx, |_, window, _| window.remove_window());
    })
    .detach();
}

/// The picture of the pane drawn alone in `any`: a page view's own render, a plugin page with its
/// embeds drawn in, else the pane's rectangle of the window's frame.
async fn picture(client: &gpui::Entity<Client>, any: gpui::AnyWindowHandle, pane: &str, full: bool, cx: &mut gpui::AsyncApp) -> Result<Vec<u8>, String> {
    let kind = client.read_with(cx, |c, _| c.solo_leaf().map(|l| l.kind.clone())).unwrap_or_default();
    let plugin = client.read_with(cx, |c, _| c.plugins.contains_key(pane));
    if kind == "web" || kind == "browser" {
        let receive = client.update(cx, |c, _| c.render_native_owned(pane, full));
        return receive.await.unwrap_or_else(|_| Err("the page view did not answer".into()));
    }
    let weak = client.downgrade();
    let pane = pane.to_owned();
    let task = any.update(cx, |_, window, cx| {
        window.spawn(cx, async move |cx| {
            if plugin {
                return super::pane_image::plugin_png(&weak, &pane, cx).await.unwrap_or_else(|| Err("the window closed".into()));
            }
            cx.update(|window, cx| window.draw(cx).clear()).ok();
            weak.update_in(cx, |c, window, _| c.cut_pane(&pane, window)).unwrap_or_else(|e| Err(e.to_string()))
        })
    }).map_err(|e| e.to_string())?;
    task.await
}

/// The size `pane` last had in any window of `server`'s wheeld.
fn last_size(cx: &App, server: &str, pane: &str) -> Option<(f32, f32)> {
    crate::window_handles().into_iter().find_map(|(_, w)| {
        let clients = std::iter::once(w.shown(cx).ok()?).chain(w.others(cx));
        clients.into_iter().map(|c| c.read(cx)).find(|c| c.server() == server).and_then(|c| c.last_sizes.get(pane).copied())
    })
}

impl Client {
    /// The size `pane` gets from its space's layout in this window: its grid cell, its card, else
    /// the tray's default.
    pub(super) fn layout_size(&self, pane: &str) -> (f32, f32) {
        let Some(space) = self.spaces.iter().find(|s| s.all().any(|l| l.id == pane)) else { return DEFAULT_SIZE };
        let area = self.grid_area();
        let (mut leaves, mut dividers) = (vec![], vec![]);
        if space.root.holds(pane) {
            crate::layout::place(&space.root, area, &HashMap::new(), &mut leaves, &mut dividers);
        } else if let Some((index, tree)) = space.popped.iter().enumerate().find(|(_, t)| t.holds(pane)) {
            let held = leaves_of(tree).iter().find_map(|l| space.frames.get(&l.id).copied());
            let frame = crate::popped::frame(held.or_else(|| self.popped_frames.borrow().remembered(tree)), index, area.w, area.h);
            let (_, body) = crate::popped::strip_and_body(Rect { x: 0., y: 0., w: frame.w, h: frame.h }, leaves_of(tree).len());
            crate::layout::place(tree, body, &HashMap::new(), &mut leaves, &mut dividers);
        }
        leaves.into_iter().find(|p| p.leaf.id == pane).map_or(DEFAULT_SIZE, |p| (p.rect.w, p.rect.h))
    }
}
