//! The windows as the last run left them, and "Restore windows at launch" (AppModel+Windows.swift's
//! WindowLayout.saved/save and restoresWindows, WindowManager's saved frames). Every change to the
//! app's list of windows, and every move or resize, writes the list to a file; quitting stops the
//! writing before GPUI drops the windows, so the file keeps what was open. At launch the file says
//! what to open: every window on its session and space at its frame, and every little window at
//! its own; with the setting off, one window on the session the focused one showed.
use crate::windows::Registry;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::path::PathBuf;

/// A window's bounds from its display's top left, as GPUI's `window.bounds()` gives them and its
/// window options take them: x, y, width and height, in points.
pub type Frame = [f32; 4];

/// Where a window was: its display, by the uuid that display keeps across launches, and its bounds
/// on it (in full screen, the bounds it goes back to).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub display: String,
    pub frame: Frame,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fullscreen: bool,
}

impl Place {
    /// The one of `displays` (uuid, handle) the window was on; none when that display is not
    /// connected or the frame is empty.
    pub fn on<D: Copy>(&self, displays: &[(String, D)]) -> Option<D> {
        let sized = self.frame[2] > 0. && self.frame[3] > 0.;
        displays.iter().find(|(uuid, _)| sized && *uuid == self.display).map(|(_, display)| *display)
    }

    /// The frame on its display, now `width` by `height` points: as saved while its middle is on
    /// it, else (the display's scaling changed) shrunk to fit and moved inside.
    pub fn fitted(&self, [width, height]: [f32; 2]) -> Frame {
        let [x, y, w, h] = self.frame;
        if (0. ..width).contains(&(x + w / 2.)) && (0. ..height).contains(&(y + h / 2.)) {
            return self.frame;
        }
        let (w, h) = (w.min(width), h.min(height));
        [x.clamp(0., width - w), y.clamp(0., height - h), w, h]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    /// The paired wheeld it showed, by id; none for this Mac's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default)]
    pub sidebar: bool,
    /// The sidebar's width when the person dragged it off the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f32>,
    /// The hosts folded in its sidebar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsed: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub place: Option<Place>,
    #[serde(default)]
    pub focused: bool,
    /// What the window's body showed (`Client::mode`); none for the spaces grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The pane zoomed in the space shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoomed: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedLittle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub space: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub place: Option<Place>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoomed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// "Restore windows at launch"; on until the person turns it off.
    #[serde(default = "yes")]
    pub restore: bool,
    /// Whether unseen permission requests badge the macOS Dock icon.
    #[serde(default = "yes")]
    pub badge_dock: bool,
    /// Whether a pane with another view (chat or terminal) floats a button that switches to it.
    #[serde(default = "yes")]
    pub view_button: bool,
    #[serde(default)]
    pub windows: Vec<SavedWindow>,
    #[serde(default)]
    pub littles: Vec<SavedLittle>,
    /// Where the main window closed last was, for the next new window.
    #[serde(default)]
    pub closed: Option<Place>,
    /// The background spaces the app has placed in a window (`Registry::placed`).
    #[serde(default)]
    pub placed: Vec<SavedPlaced>,
}

/// One placed background space: its wheeld (none for this Mac's) and its id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPlaced {
    #[serde(default)]
    pub server: Option<String>,
    pub space: String,
}

fn yes() -> bool {
    true
}

impl Default for Saved {
    fn default() -> Self {
        Self { restore: true, badge_dock: true, view_button: true, windows: vec![], littles: vec![], closed: None, placed: vec![] }
    }
}

/// The saved windows launch left closed because their paired wheeld could not be reached (its
/// credential unreadable, or turned off): every write keeps them until a launch finds that wheeld
/// unpaired.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    pub windows: Vec<SavedWindow>,
    pub littles: Vec<SavedLittle>,
}

/// One window launch opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    Main(SavedWindow),
    Little(SavedLittle),
}

impl Saved {
    /// `placed` as `Registry::placed` holds it, keyed by `Endpoint::server`.
    pub fn placed(&self) -> Vec<(String, String)> {
        self.placed.iter().map(|p| (p.server.clone().unwrap_or_else(|| crate::daemon::LOCAL.into()), p.space.clone())).collect()
    }
    /// What `file` holds; the default (restore on, no windows) when it is missing or unreadable.
    pub fn load(file: Option<&PathBuf>) -> Self {
        file.and_then(|f| std::fs::read(f).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }
    pub fn write(&self, file: &PathBuf) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)
    }
    /// The app's windows now, with `restore` as the setting stands.
    pub fn of(registry: &Registry, restore: bool) -> Self {
        let focused = registry.focused().map(|w| w.id.clone());
        let remote = |server: &String| (server != crate::daemon::LOCAL).then(|| server.clone());
        let windows = registry.windows.iter().map(|w| SavedWindow {
            server: remote(&w.server),
            name: w.name.clone(),
            session: w.session.clone(),
            active: w.active.clone(),
            sidebar: w.sidebar,
            sidebar_width: (w.sidebar_width != crate::sidebar::WIDTH).then_some(w.sidebar_width),
            collapsed: w.collapsed.clone(),
            pinned: w.pinned,
            place: registry.places.get(&w.id).cloned(),
            focused: focused.as_deref() == Some(w.id.as_str()),
            mode: (w.mode != "spaces").then(|| w.mode.clone()),
            zoomed: w.zoomed.clone(),
        });
        let littles = registry.littles.iter().map(|l| SavedLittle {
            server: remote(&l.server),
            space: l.space.clone(),
            pinned: l.pinned,
            place: registry.places.get(&l.id).cloned(),
            zoomed: l.zoomed.clone(),
        });
        let placed = registry.placed.iter().map(|(server, space)| SavedPlaced { server: remote(server), space: space.clone() }).collect();
        Self { restore, windows: windows.collect(), littles: littles.collect(), closed: registry.closed.clone(), placed, ..Self::default() }
    }
    /// These windows with `held` after them; a held window is never the focused one.
    pub fn keeping(mut self, held: &Held) -> Self {
        self.windows.extend(held.windows.iter().map(|w| SavedWindow { focused: false, ..w.clone() }));
        self.littles.extend(held.littles.iter().cloned());
        self
    }
    /// What launch opens (AppModel.openLaunchWindows): every saved window and little window with
    /// the setting on; one window on the focused window's session and space with it off
    /// (WindowLayout.collapse); one with no session yet when none was saved.
    pub fn launch_plan(&self) -> Vec<Launch> {
        if self.windows.is_empty() {
            return vec![Launch::Main(SavedWindow::default())];
        }
        if !self.restore {
            let focused = self.windows.iter().find(|w| w.focused).unwrap_or(&self.windows[0]);
            return vec![Launch::Main(SavedWindow { place: None, focused: true, ..focused.clone() })];
        }
        // The focused window opens last, so it is the newest and the focused one again.
        let mut mains: Vec<&SavedWindow> = self.windows.iter().filter(|w| !w.focused).collect();
        mains.extend(self.windows.iter().filter(|w| w.focused));
        mains.into_iter().cloned().map(Launch::Main).chain(self.littles.iter().cloned().map(Launch::Little)).collect()
    }
}

/// The file this client keeps its windows in for the daemon at `ws`: session and space ids are a
/// daemon's own, so each daemon (by port) gets its file. `WHEEL_GPUI_WINDOWS_FILE` names another;
/// a hidden check run without it keeps them in memory only.
pub fn default_file(ws: &str, hidden: bool) -> Option<PathBuf> {
    if let Some(file) = std::env::var_os("WHEEL_GPUI_WINDOWS_FILE") {
        return Some(PathBuf::from(file));
    }
    (!hidden).then(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(format!("Library/Application Support/wheel-gpui/windows-{}.json", crate::popped::port_of(ws))))
}

/// The app's one writer: where it writes, the setting, and whether the app is quitting.
#[derive(Default)]
struct Writer {
    file: Option<PathBuf>,
    restore: bool,
    badge_dock: bool,
    view_button: bool,
    quitting: bool,
    started: bool,
    held: Held,
}

thread_local! {
    static WRITER: RefCell<Writer> = RefCell::default();
}

/// Point the writer at `file` with the setting `restore` as the file had it; true the first time
/// in the app, when the caller wires the writer to the app's changes.
pub fn begin(file: Option<PathBuf>, restore: bool, badge_dock: bool, view_button: bool) -> bool {
    WRITER.with(|w| {
        let mut w = w.borrow_mut();
        let first = !w.started;
        w.started = true;
        w.file = file;
        w.restore = restore;
        w.badge_dock = badge_dock;
        w.view_button = view_button;
        w.quitting = false;
        first
    })
}

/// Write the windows now, unless the app is quitting or keeps no file.
pub fn save() {
    let Some((file, restore, badge_dock, view_button, held)) = WRITER.with(|w| {
        let w = w.borrow();
        (!w.quitting).then(|| w.file.clone().map(|f| (f, w.restore, w.badge_dock, w.view_button, w.held.clone()))).flatten()
    }) else {
        return;
    };
    let mut saved = crate::windows::with(|r| Saved::of(r, restore).keeping(&held));
    saved.badge_dock = badge_dock;
    saved.view_button = view_button;
    if let Err(error) = saved.write(&file) {
        eprintln!("wheel-gpui: the windows were not saved to {}: {error}", file.display());
    }
}

/// Stop writing: the app is quitting, or launch failed and must leave the file as it found it.
pub fn stop() {
    WRITER.with(|w| w.borrow_mut().quitting = true);
}

/// Keep `held` in every write from now on, in place of what was held before.
pub fn hold(held: Held) {
    WRITER.with(|w| w.borrow_mut().held = held);
}

/// "Restore windows at launch" as it stands.
pub fn restores() -> bool {
    WRITER.with(|w| {
        let w = w.borrow();
        if w.started { w.restore } else { true }
    })
}

/// Turn "Restore windows at launch" on or off, and write it.
pub fn set_restores(on: bool) {
    WRITER.with(|w| w.borrow_mut().restore = on);
    eprintln!("wheel-gpui: restore windows at launch: {on}");
    save();
}

pub fn badges_dock() -> bool {
    WRITER.with(|w| {
        let w = w.borrow();
        !w.started || w.badge_dock
    })
}

pub fn set_badges_dock(on: bool) {
    WRITER.with(|w| w.borrow_mut().badge_dock = on);
    save();
}

/// "Show chat / terminal button" as it stands.
pub fn shows_view_button() -> bool {
    WRITER.with(|w| {
        let w = w.borrow();
        !w.started || w.view_button
    })
}

pub fn set_shows_view_button(on: bool) {
    WRITER.with(|w| w.borrow_mut().view_button = on);
    save();
}

/// The file the writer writes, if any.
pub fn file() -> Option<PathBuf> {
    WRITER.with(|w| w.borrow().file.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::{Little, Record};

    fn place(display: &str, frame: Frame) -> Place {
        Place { display: display.into(), frame, fullscreen: false }
    }

    fn window(session: &str, active: &str, focused: bool, frame: Frame) -> SavedWindow {
        SavedWindow { session: Some(session.into()), active: Some(active.into()), sidebar: true, place: Some(place("main", frame)), focused, ..Default::default() }
    }

    #[test]
    fn the_view_button_is_on_unless_the_file_turns_it_off() {
        assert!(serde_json::from_str::<Saved>("{}").unwrap().view_button);
        assert!(!serde_json::from_str::<Saved>(r#"{"view_button": false}"#).unwrap().view_button);
    }

    #[test]
    fn launch_opens_every_saved_window_with_the_focused_one_last() {
        let a = window("n1", "s1", true, [0., 32., 1200., 720.]);
        let b = window("n2", "s2", false, [1400., 32., 1200., 720.]);
        let little = SavedLittle { server: None, space: "s3".into(), pinned: true, place: Some(place("main", [10., 40., 480., 330.])), zoomed: None };
        let saved = Saved { restore: true, windows: vec![a.clone(), b.clone()], littles: vec![little.clone()], ..Default::default() };
        assert_eq!(saved.launch_plan(), vec![Launch::Main(b), Launch::Main(a), Launch::Little(little)]);
    }

    #[test]
    fn with_restore_off_launch_opens_one_window_on_the_focused_session() {
        let saved = Saved { restore: false, windows: vec![window("n1", "s1", false, [0., 0., 1., 1.]), window("n2", "s2", true, [0., 0., 1., 1.])], littles: vec![], ..Default::default() };
        let plan = saved.launch_plan();
        assert_eq!(plan.len(), 1);
        let Launch::Main(only) = &plan[0] else { panic!("{plan:?}") };
        assert_eq!((only.session.as_deref(), only.active.as_deref(), only.place.clone()), (Some("n2"), Some("s2"), None));
        let named = Saved { restore: false, windows: vec![SavedWindow { name: Some("Notes".into()), pinned: true, focused: true, ..window("n1", "s1", true, [0., 0., 1., 1.]) }], littles: vec![], ..Default::default() };
        let Launch::Main(kept) = &named.launch_plan()[0] else { panic!() };
        assert_eq!((kept.name.as_deref(), kept.pinned), (Some("Notes"), true));
        assert_eq!(Saved::default().launch_plan(), vec![Launch::Main(SavedWindow::default())]);
    }

    #[test]
    fn the_registry_saves_and_loads_back() {
        let mut registry = Registry::default();
        registry.put(Record { id: "w1".into(), name: Some("Notes".into()), session: Some("n1".into()), active: Some("s1".into()), sidebar: false, collapsed: vec!["dev".into()], pinned: true, mode: "board/main".into(), zoomed: Some("p1".into()), ..Default::default() });
        registry.put(Record { id: "w2".into(), server: "dev".into(), session: Some("n2".into()), active: Some("s2".into()), sidebar: true, ..Default::default() });
        registry.put_little(Little { id: "w3".into(), space: "s3".into(), owner: Some("w1".into()), ..Default::default() });
        let full = Place { fullscreen: true, ..place("left", [0., 32., 1200., 720.]) };
        registry.set_place("w1", full.clone());
        registry.set_place("w3", place("main", [50., 60., 480., 330.]));
        registry.focused = Some("w1".into());
        let saved = Saved::of(&registry, false);
        assert_eq!(saved.windows[0], SavedWindow { server: None, name: Some("Notes".into()), session: Some("n1".into()), active: Some("s1".into()), sidebar: false, sidebar_width: None, collapsed: vec!["dev".into()], pinned: true, place: Some(full), focused: true, mode: Some("board/main".into()), zoomed: Some("p1".into()) });
        assert_eq!((saved.windows[1].server.as_deref(), saved.windows[1].place.clone(), saved.windows[1].focused, saved.windows[1].mode.clone()), (Some("dev"), None, false, None));
        assert_eq!(saved.littles, vec![SavedLittle { server: None, space: "s3".into(), pinned: false, place: Some(place("main", [50., 60., 480., 330.])), zoomed: None }]);
        let file = std::env::temp_dir().join(format!("wheel-gpui-saved-test-{}.json", std::process::id()));
        saved.write(&file).unwrap();
        assert_eq!(Saved::load(Some(&file)), saved);
        let _ = std::fs::remove_file(&file);
        assert_eq!(Saved::load(None), Saved::default());
    }

    #[test]
    fn a_held_window_stays_in_the_file_and_is_never_the_focused_one() {
        let mut registry = Registry::default();
        registry.put(Record { id: "w1".into(), session: Some("n1".into()), ..Default::default() });
        registry.focused = Some("w1".into());
        let away = SavedWindow { server: Some("dev".into()), focused: true, ..window("n2", "s2", true, [0., 0., 1., 1.]) };
        let little = SavedLittle { server: Some("dev".into()), space: "s3".into(), pinned: false, place: None, zoomed: None };
        let saved = Saved::of(&registry, true).keeping(&Held { windows: vec![away.clone()], littles: vec![little.clone()] });
        assert_eq!(saved.windows.len(), 2);
        assert!(saved.windows[0].focused);
        assert_eq!(saved.windows[1], SavedWindow { focused: false, ..away });
        assert_eq!(saved.littles, vec![little]);
    }

    #[test]
    fn a_closed_window_leaves_its_frame_for_the_next_one() {
        let mut registry = Registry::default();
        registry.put(Record { id: "w1".into(), ..Default::default() });
        registry.put_little(Little { id: "w2".into(), space: "s".into(), ..Default::default() });
        registry.set_place("w1", place("main", [10., 40., 900., 600.]));
        registry.set_place("w2", place("main", [5., 5., 300., 200.]));
        registry.remove("w2");
        assert_eq!(registry.closed, None, "a little window's place is not a main window's");
        registry.remove("w1");
        assert_eq!(registry.closed, Some(place("main", [10., 40., 900., 600.])));
        assert_eq!(Saved::of(&registry, true).closed, Some(place("main", [10., 40., 900., 600.])));
    }

    #[test]
    fn a_place_is_restored_only_on_the_display_it_was_on() {
        let displays = [("main".to_owned(), 1), ("left".to_owned(), 2)];
        assert_eq!(place("left", [791., 757., 2649., 969.]).on(&displays), Some(2));
        assert_eq!(place("gone", [791., 757., 2649., 969.]).on(&displays), None);
        assert_eq!(place("left", [0., 0., 0., 969.]).on(&displays), None);
    }

    #[test]
    fn a_frame_left_off_a_rescaled_display_is_moved_onto_it() {
        assert_eq!(place("main", [2400., 200., 1200., 720.]).fitted([3840., 2160.]), [2400., 200., 1200., 720.]);
        assert_eq!(place("main", [2400., 200., 1200., 720.]).fitted([1920., 1080.]), [720., 200., 1200., 720.]);
        assert_eq!(place("main", [100., 1500., 2649., 969.]).fitted([1920., 1080.]), [0., 111., 1920., 969.]);
    }

    #[test]
    fn a_file_with_no_places_still_opens_its_windows() {
        let old = r#"{"restore":true,"windows":[{"session":"n1","active":"s1","sidebar":true,"frame":[-2649,683,2649,969],"focused":true}],"littles":[{"space":"s2","frame":[0,0,480,330]}],"last_closed":[0,0,1200,720]}"#;
        let saved: Saved = serde_json::from_str(old).unwrap();
        assert_eq!((saved.windows[0].active.as_deref(), saved.windows[0].place.clone(), saved.littles.len(), saved.closed), (Some("s1"), None, 1, None));
    }
}
