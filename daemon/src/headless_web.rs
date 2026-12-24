//! `pane_render` of a web page: a web, browser or plugin-page pane (ADR-0081).
//!
//! wheeld runs the Chromium this machine already has, with no window, once for each picture, and
//! speaks the DevTools protocol to it over two inherited pipes, so no debugging port is open. The
//! browser draws with SwiftShader, its software renderer, so a canvas draws the same with or without
//! a GPU. It is a process of its own with a fresh profile: a hang, a crash or a lost device ends the
//! render, never wheeld.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};

/// Where renders keep their browser profiles, in the instance directory.
pub const PROFILES_DIR: &str = "render-browsers";
/// Names the browser to run instead of the first one found; `none` turns web renders off.
pub const BROWSER_ENV: &str = "WHEELD_BROWSER";
/// The longest a caller may ask a page to be left to run before its picture.
pub const MAX_WAIT: Duration = Duration::from_secs(60);
/// What a render may take beyond the wait asked for.
const DEADLINE: Duration = Duration::from_secs(60);
/// How long the page's load event is waited for.
const LOAD: Duration = Duration::from_secs(20);
/// A page that never stops changing (an animation, a spinner) is pictured after this long.
const SETTLE_MOST: Duration = Duration::from_secs(12);
/// A page still one flat colour after this long draws nothing.
const FLAT_MOST: Duration = Duration::from_secs(30);
/// How long after the load event a picture is taken at the soonest.
const SETTLE_LEAST: Duration = Duration::from_millis(1000);
/// Between two pictures of a page that is compared with itself.
const BETWEEN: Duration = Duration::from_millis(700);
/// No request started or finished for this long: the page has what it asked for.
const QUIET: Duration = Duration::from_millis(500);
/// The most messages from the page a reply carries.
const MOST_NOTES: usize = 5;

/// One page to picture.
pub struct WebPage {
    /// The address, with the client token when it is one of wheeld's own pages.
    pub url: String,
    /// The address as logs and errors name it.
    pub name: String,
    /// The viewport in points.
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// A phone or tablet: a touch screen with a mobile viewport.
    pub touch: bool,
    /// What the client paints behind a page with no background of its own.
    pub background: u32,
    /// The least time the page is left to run after it loads.
    pub wait: Duration,
}

/// The page's picture, `width` × `height` points at `scale`.
pub struct Shot {
    pub image: image::RgbaImage,
    /// The browser and the renderer, as in `Chrome/145, SwiftShader (/usr/bin/chromium)`.
    pub renderer: String,
    /// What a reader of the picture should know: the page's errors, and whether it was still
    /// changing.
    pub notes: Vec<String>,
}

/// The browser wheeld draws web pages with: `named` ([`BROWSER_ENV`]), else a Chromium on
/// `path`, a Mac's applications, or the newest one Playwright downloaded under `home`.
pub fn find_browser(named: Option<&str>, path: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    match named {
        Some("none") => return Err(format!("no renderer: {BROWSER_ENV} is none")),
        Some(named) if !named.is_empty() => {
            let file = PathBuf::from(named);
            return match file.is_file() {
                true => Ok(file),
                false => Err(format!("no renderer: {BROWSER_ENV} names {named}, which is no file")),
            };
        }
        _ => {}
    }
    for name in ["chrome-headless-shell", "chromium", "chromium-browser", "google-chrome", "google-chrome-stable"] {
        if let Some(file) = std::env::split_paths(path).map(|dir| dir.join(name)).find(|f| f.is_file()) {
            return Ok(file);
        }
    }
    if cfg!(target_os = "macos") {
        let apps = ["Google Chrome.app/Contents/MacOS/Google Chrome", "Chromium.app/Contents/MacOS/Chromium"];
        let roots = [Some(PathBuf::from("/Applications")), home.map(|h| h.join("Applications"))];
        if let Some(file) = roots.iter().flatten().flat_map(|root| apps.iter().map(move |app| root.join(app))).find(|f| f.is_file()) {
            return Ok(file);
        }
    }
    if let Some(file) = home.and_then(playwright) {
        return Ok(file);
    }
    Err(format!(
        "no renderer: no Chromium on this machine (looked on PATH, in Applications and in Playwright's cache); install one (`npx playwright install chromium`, or the chromium package) or name it in {BROWSER_ENV}"
    ))
}

/// The newest Chromium in Playwright's cache under `home`, the headless shell before the whole browser.
fn playwright(home: &Path) -> Option<PathBuf> {
    let cache = home.join(if cfg!(target_os = "macos") { "Library/Caches/ms-playwright" } else { ".cache/ms-playwright" });
    let folders: Vec<String> = std::fs::read_dir(&cache).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    for (prefix, binaries) in [
        ("chromium_headless_shell-", &["chrome-headless-shell"][..]),
        ("chromium-", &["chrome", "Google Chrome for Testing", "Chromium"][..]),
    ] {
        let mut versions: Vec<(u32, &String)> = folders.iter().filter_map(|f| Some((f.strip_prefix(prefix)?.parse().ok()?, f))).collect();
        versions.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        for (_, folder) in versions {
            // <folder>/<platform>/<binary>, or on a Mac <platform>/<name>.app/Contents/MacOS/<binary>.
            for platform in std::fs::read_dir(cache.join(folder)).into_iter().flatten().flatten().map(|e| e.path()) {
                for binary in binaries {
                    let mac = platform.join(format!("{binary}.app/Contents/MacOS/{binary}"));
                    if let Some(file) = [platform.join(binary), mac].into_iter().find(|f| f.is_file()) {
                        return Some(file);
                    }
                }
            }
        }
    }
    None
}

/// The running browser, killed with everything it started and its profile removed when dropped.
struct Browser {
    child: Child,
    profile: PathBuf,
}

impl Drop for Browser {
    fn drop(&mut self) {
        // SAFETY: kill takes no pointers; the group is the child's own (process_group(0)).
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
        // Its helpers may still be writing for a moment after the group is signalled.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.profile).is_ok() || !self.profile.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        tracing::warn!(profile = %self.profile.display(), "a render's browser profile was not removed");
    }
}

/// `fd` again, above the two numbers the browser reads its pipes from.
fn above_the_pipes(fd: &impl std::os::fd::AsRawFd) -> Result<OwnedFd, String> {
    // SAFETY: F_DUPFD_CLOEXEC returns a new descriptor that nothing else owns.
    let copy = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
    if copy < 0 {
        return Err(format!("duplicate a pipe: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: `copy` is open and owned by no one else.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}

/// Starts `browser` with a fresh profile at `profile`, `scale` device pixels to a point, and returns
/// it with the two ends of its DevTools pipe.
fn start(browser: &Path, profile: PathBuf, scale: f32) -> Result<(Browser, std::io::PipeWriter, std::io::PipeReader), String> {
    let pipe = || std::io::pipe().map_err(|e| format!("make a pipe: {e}"));
    let (child_reads, ours_writes) = pipe()?;
    let (ours_reads, child_writes) = pipe()?;
    let (child_in, child_out) = (above_the_pipes(&child_reads)?, above_the_pipes(&child_writes)?);
    let (in_fd, out_fd) = (child_in.as_raw_fd(), child_out.as_raw_fd());
    std::fs::create_dir_all(&profile).map_err(|e| format!("make {}: {e}", profile.display()))?;
    let mut command = Command::new(browser);
    command
        .arg("--headless")
        .arg("--remote-debugging-pipe")
        .arg(format!("--user-data-dir={}", profile.display()))
        // The browser's own scale, not an emulated one: an emulated scale leaves
        // `devicePixelContentBoxSize` in points, so a canvas app lays itself out at half its size.
        .arg(format!("--force-device-scale-factor={scale}"))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            // Chrome on a Mac asks the person for their keychain without these two.
            "--use-mock-keychain",
            "--password-store=basic",
            "--hide-scrollbars",
            "--mute-audio",
            "--force-color-profile=srgb",
            // WebGL and WebGPU in software, so a canvas draws with no GPU.
            "--use-angle=swiftshader",
            "--enable-unsafe-swiftshader",
            "--enable-unsafe-webgpu",
            "--use-webgpu-adapter=swiftshader",
        ])
        // On Linux a WebGPU canvas reaches the picture only when the browser composites with
        // Vulkan too; without these it is blank.
        .args(cfg!(target_os = "linux").then_some(["--enable-features=Vulkan", "--use-vulkan=swiftshader"]).into_iter().flatten())
        .arg("about:blank")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    // SAFETY: dup2 is async-signal-safe, and both descriptors stay open until after the spawn.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(in_fd, 3) < 0 || libc::dup2(out_fd, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().map_err(|e| {
        let _ = std::fs::remove_dir_all(&profile);
        format!("no renderer: cannot start {}: {e}", browser.display())
    })?;
    // The child's ends are dropped with this call, so its exit ends our read.
    Ok((Browser { child, profile }, ours_writes, ours_reads))
}

/// What the page has done so far, from the protocol's events.
#[derive(Default)]
struct Seen {
    loaded: Option<Instant>,
    /// The last time a request started or finished.
    busy: Option<Instant>,
    /// The HTTP status of the page's own document.
    status: Option<u64>,
    notes: Vec<String>,
    crashed: bool,
}

/// One DevTools connection, to one page.
struct Devtools {
    write: std::io::PipeWriter,
    messages: mpsc::Receiver<Value>,
    next: u64,
    session: Option<String>,
    frame: String,
    deadline: Instant,
    seen: Seen,
}

impl Devtools {
    fn new(write: std::io::PipeWriter, read: std::io::PipeReader, deadline: Instant) -> Result<Self, String> {
        let (tx, messages) = mpsc::channel();
        std::thread::Builder::new()
            .name("wheeld-devtools".into())
            .spawn(move || {
                for message in BufReader::new(read).split(0) {
                    let Ok(message) = message else { return };
                    let Ok(value) = serde_json::from_slice(&message) else { continue };
                    if tx.send(value).is_err() {
                        return;
                    }
                }
            })
            .map_err(|e| format!("start the reader thread: {e}"))?;
        Ok(Devtools { write, messages, next: 0, session: None, frame: String::new(), deadline, seen: Seen::default() })
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64, String> {
        self.next += 1;
        let mut message = json!({ "id": self.next, "method": method, "params": params });
        if let Some(session) = &self.session {
            message["sessionId"] = json!(session);
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.write.write_all(&bytes).map_err(|e| format!("the browser stopped: {e}"))?;
        Ok(self.next)
    }

    /// Calls `method` and waits for its result, taking in the events that come first.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.send(method, params)?;
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            let message = self.messages.recv_timeout(left).map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => format!("the browser did not answer {method} in time"),
                mpsc::RecvTimeoutError::Disconnected => format!("the browser stopped during {method}"),
            })?;
            if message["id"].as_u64() == Some(id) {
                if let Some(error) = message["error"]["message"].as_str() {
                    return Err(format!("{method}: {error}"));
                }
                return Ok(message["result"].clone());
            }
            self.event(&message)?;
        }
    }

    /// Takes in events for `time`.
    fn pump(&mut self, time: Duration) -> Result<(), String> {
        let until = (Instant::now() + time).min(self.deadline);
        loop {
            match self.messages.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(message) => self.event(&message)?,
                Err(mpsc::RecvTimeoutError::Timeout) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("the browser stopped".into()),
            }
        }
    }

    fn event(&mut self, message: &Value) -> Result<(), String> {
        let params = &message["params"];
        match message["method"].as_str().unwrap_or_default() {
            "Page.loadEventFired" => self.seen.loaded = Some(Instant::now()),
            "Network.requestWillBeSent" | "Network.loadingFinished" | "Network.loadingFailed" => self.seen.busy = Some(Instant::now()),
            "Network.responseReceived" => {
                self.seen.busy = Some(Instant::now());
                if params["type"] == "Document" && params["frameId"].as_str() == Some(&self.frame) {
                    self.seen.status = params["response"]["status"].as_u64();
                }
            }
            "Runtime.exceptionThrown" => {
                let detail = &params["exceptionDetails"];
                let text = detail["exception"]["description"].as_str().or(detail["text"].as_str()).unwrap_or("an exception");
                self.note(format!("page error: {text}"));
            }
            "Runtime.consoleAPICalled" if params["type"] == "error" => {
                let text: Vec<&str> = params["args"].as_array().into_iter().flatten().filter_map(|a| a["value"].as_str().or(a["description"].as_str())).collect();
                self.note(format!("console error: {}", text.join(" ")));
            }
            "Inspector.targetCrashed" => self.seen.crashed = true,
            // A dialog stops the page's scripts until it is answered.
            "Page.javascriptDialogOpening" => {
                self.note(format!("the page opened a dialog, dismissed: {}", params["message"].as_str().unwrap_or_default()));
                self.send("Page.handleJavaScriptDialog", json!({ "accept": false }))?;
            }
            _ => {}
        }
        if self.seen.crashed {
            return Err("the page's process crashed".into());
        }
        Ok(())
    }

    fn note(&mut self, note: String) {
        let note: String = note.lines().next().unwrap_or_default().chars().take(240).collect();
        if self.seen.notes.len() < MOST_NOTES && !self.seen.notes.contains(&note) {
            self.seen.notes.push(note);
        }
    }

    fn picture(&mut self) -> Result<Vec<u8>, String> {
        let reply = self.call("Page.captureScreenshot", json!({ "format": "png", "optimizeForSpeed": true }))?;
        base64::engine::general_purpose::STANDARD
            .decode(reply["data"].as_str().unwrap_or_default())
            .map_err(|e| format!("decode the picture: {e}"))
    }
}

/// The colour every pixel of `image` is, when they are all the same.
fn one_colour(image: &image::RgbaImage) -> Option<[u8; 4]> {
    let first = image.pixels().next()?.0;
    image.pixels().all(|p| p.0 == first).then_some(first)
}

/// Pictures `page` with `browser`, keeping its profile under `dir`. Blocking.
pub fn draw(browser: &Path, dir: &Path, page: &WebPage) -> Result<Shot, String> {
    static PROFILES: AtomicU64 = AtomicU64::new(0);
    let profile = dir.join(format!("{}-{}", std::process::id(), PROFILES.fetch_add(1, Ordering::Relaxed)));
    let (_running, write, read) = start(browser, profile, page.scale)?;
    let wait = page.wait.min(MAX_WAIT);
    let mut devtools = Devtools::new(write, read, Instant::now() + DEADLINE + wait)?;

    let version = devtools.call("Browser.getVersion", json!({}))?;
    let product = version["product"].as_str().unwrap_or("Chromium").to_owned();
    devtools.call("Browser.setDownloadBehavior", json!({ "behavior": "deny" }))?;
    let target = devtools.call("Target.createTarget", json!({ "url": "about:blank" }))?;
    let attached = devtools.call("Target.attachToTarget", json!({ "targetId": target["targetId"], "flatten": true }))?;
    devtools.session = attached["sessionId"].as_str().map(str::to_owned);
    for domain in ["Page.enable", "Runtime.enable", "Network.enable", "Inspector.enable"] {
        devtools.call(domain, json!({}))?;
    }
    devtools.call(
        "Emulation.setDeviceMetricsOverride",
        json!({ "width": page.width.round() as u32, "height": page.height.round() as u32, "deviceScaleFactor": 0, "mobile": page.touch }),
    )?;
    if page.touch {
        devtools.call("Emulation.setTouchEmulationEnabled", json!({ "enabled": true }))?;
    }
    // Some sites refuse a browser that calls itself headless.
    if let Some(agent) = version["userAgent"].as_str() {
        let agent = agent.replace("HeadlessChrome", "Chrome");
        devtools.call("Emulation.setUserAgentOverride", json!({ "userAgent": agent }))?;
    }
    devtools.call("Emulation.setEmulatedMedia", json!({ "features": [{ "name": "prefers-color-scheme", "value": "dark" }] }))?;
    let [_, r, g, b] = page.background.to_be_bytes();
    devtools.call("Emulation.setDefaultBackgroundColorOverride", json!({ "color": { "r": r, "g": g, "b": b, "a": 1 } }))?;

    let frames = devtools.call("Page.getFrameTree", json!({}))?;
    devtools.frame = frames["frameTree"]["frame"]["id"].as_str().unwrap_or_default().to_owned();
    devtools.seen = Seen::default();
    let went = devtools.call("Page.navigate", json!({ "url": page.url }))?;
    if let Some(error) = went["errorText"].as_str() {
        return Err(format!("{} did not open: {error}", page.name));
    }
    let asked = Instant::now();
    while devtools.seen.loaded.is_none() && asked.elapsed() < LOAD {
        devtools.pump(Duration::from_millis(100))?;
    }
    if let Some(status) = devtools.seen.status.filter(|s| *s >= 400) {
        return Err(format!("{} answered {status}", page.name));
    }
    let loaded = devtools.seen.loaded.unwrap_or_else(|| {
        devtools.note(format!("the page had not finished loading after {}s", LOAD.as_secs()));
        Instant::now()
    });
    // Text drawn before its font arrives is a different picture.
    devtools.call("Runtime.evaluate", json!({ "expression": "Promise.race([document.fonts.ready, new Promise(r => setTimeout(r, 5000))]).then(() => 0)", "awaitPromise": true }))?;
    devtools.pump((loaded + wait.max(SETTLE_LEAST)).saturating_duration_since(Instant::now()))?;

    let settling = Instant::now();
    let mut before = devtools.picture()?;
    let shot = loop {
        devtools.pump(BETWEEN)?;
        let now = devtools.picture()?;
        let quiet = devtools.seen.busy.is_none_or(|at| at.elapsed() >= QUIET);
        let still = now == before;
        let late = settling.elapsed() >= SETTLE_MOST;
        // The last chance, with room left for one more picture.
        let last = settling.elapsed() >= FLAT_MOST || devtools.deadline.saturating_duration_since(Instant::now()) < Duration::from_secs(15);
        if (still && quiet) || late || last {
            let image = image::load_from_memory(&now).map_err(|e| format!("read the picture: {e}"))?.into_rgba8();
            // A page still starting (a WebAssembly app, a canvas) is one flat colour: keep waiting.
            match one_colour(&image) {
                None => {
                    if !still {
                        devtools.note("the page was still changing when it was pictured".into());
                    }
                    break image;
                }
                Some([r, g, b, _]) if last => {
                    let errors = devtools.seen.notes.join("; ");
                    let errors = if errors.is_empty() { errors } else { format!(" ({errors})") };
                    return Err(format!("{} drew nothing but the colour #{r:02x}{g:02x}{b:02x}{errors}", page.name));
                }
                Some(_) => {}
            }
        }
        before = now;
    };
    Ok(Shot { image: shot, renderer: format!("{product}, SwiftShader ({})", browser.display()), notes: devtools.seen.notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(body: &str) -> WebPage {
        let url = format!("data:text/html,<body style=\"margin:0;background:%23000\">{body}");
        WebPage { url, name: "the test page".into(), width: 200., height: 100., scale: 2., touch: false, background: 0, wait: Duration::ZERO }
    }

    fn browser() -> Option<PathBuf> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let found = find_browser(std::env::var(BROWSER_ENV).ok().as_deref(), &std::env::var("PATH").unwrap_or_default(), home.as_deref());
        found.map_err(|why| eprintln!("skipped: {why}")).ok()
    }

    /// A WebGL canvas cleared to green: software WebGL works with no window and no GPU. A machine
    /// with no Chromium says so and passes.
    #[test]
    fn a_webgl_canvas_is_in_the_picture_at_the_size_and_scale_asked() {
        let Some(browser) = browser() else { return };
        let dir = tempfile::tempdir().unwrap();
        let canvas = "<canvas id=c width=200 height=50 style=\"display:block\"></canvas><script>const g=c.getContext('webgl2');g.clearColor(0,1,0,1);g.clear(g.COLOR_BUFFER_BIT)</script>";
        let shot = draw(&browser, dir.path(), &page(canvas)).unwrap();
        assert_eq!(shot.image.dimensions(), (400, 200));
        assert_eq!(shot.image.get_pixel(10, 10).0, [0, 255, 0, 255], "the canvas");
        assert_eq!(shot.image.get_pixel(10, 150).0, [0, 0, 0, 255], "below it");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "the profile is removed");
    }

    /// A canvas app sizes its backing store from `devicePixelContentBoxSize`: it must be in device
    /// pixels, or the app draws itself at the wrong size.
    #[test]
    fn a_canvas_is_told_its_size_in_device_pixels() {
        let Some(browser) = browser() else { return };
        let dir = tempfile::tempdir().unwrap();
        let body = "<div id=d style=\"width:100px;height:100px;background:%23f00\"></div><script>new ResizeObserver(([e])=>{if(e.devicePixelContentBoxSize[0].inlineSize==200)d.style.background='rgb(0,255,0)'}).observe(d)</script>";
        let shot = draw(&browser, dir.path(), &page(body)).unwrap();
        assert_eq!(shot.image.dimensions(), (400, 200));
        assert_eq!(shot.image.get_pixel(150, 150).0, [0, 255, 0, 255]);
    }

    #[test]
    fn a_named_browser_wins_and_none_turns_renders_off() {
        let dir = tempfile::tempdir().unwrap();
        let on_path = dir.path().join("chromium");
        std::fs::write(&on_path, "").unwrap();
        let path = dir.path().display().to_string();
        assert_eq!(find_browser(None, &path, None).unwrap(), on_path);
        assert!(find_browser(Some("none"), &path, None).unwrap_err().starts_with("no renderer:"));
        assert!(find_browser(Some("/nowhere/chrome"), &path, None).unwrap_err().contains("is no file"));
    }

    #[test]
    fn the_newest_playwright_headless_shell_is_found() {
        let home = tempfile::tempdir().unwrap();
        let cache = home.path().join(if cfg!(target_os = "macos") { "Library/Caches/ms-playwright" } else { ".cache/ms-playwright" });
        for folder in ["chromium-1300", "chromium_headless_shell-999", "chromium_headless_shell-1200"] {
            let platform = cache.join(folder).join("chrome-linux64");
            std::fs::create_dir_all(&platform).unwrap();
            std::fs::write(platform.join(if folder.starts_with("chromium-") { "chrome" } else { "chrome-headless-shell" }), "").unwrap();
        }
        let found = playwright(home.path()).unwrap();
        assert!(found.starts_with(cache.join("chromium_headless_shell-1200")), "{}", found.display());
    }
}
