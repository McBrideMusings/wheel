//! A reply's inline images, the port of WheelUI's `ChatImageLoader`: a Markdown image of a file
//! is fetched from wheeld (`GET /file`, read against the agent's directory, so the file is the one
//! on the daemon's machine) and drawn at its own size up to `chat.images.max_height`; a click opens the file
//! beside the chat as a click on a link to it does. A web image is fetched by this app, only after a
//! click on its placeholder. `/state`
//! lists every image a reply drew under `chat_images`, by agent.
use super::*;

pub use wheel_plugin_view::images::*;

impl Client {
    /// Fetch from wheeld the images the last frame found.
    pub(super) fn ask_images(&mut self, cx: &mut Context<Self>) {
        // A web image comes from its own host, so wheeld's link does not matter; one already
        // answered is not fetched again.
        let web: Vec<(String, String)> = {
            let mut asks = self.images.asks.borrow_mut();
            let (web, files) = std::mem::take(&mut *asks).into_iter().partition(|key| is_web(&key.1));
            *asks = files;
            web
        };
        for key in web {
            if !matches!(self.images.loads.borrow().get(&key), Some(Load::Waiting)) {
                continue;
            }
            self.images.fetching.insert(key.clone());
            let connection = self.images.connection;
            let url = key.1.clone();
            let (done, answer) = futures::channel::oneshot::channel();
            std::thread::spawn(move || done.send(if is_video(&url) { web_poster(&url) } else { fetch_web(&url) }));
            cx.spawn(async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    if this.images.connection == connection {
                        this.on_image(key, answer, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if self.link != Link::Up {
            // Asked again once the link is up.
            let asks: Vec<(String, String)> = self.images.asks.borrow_mut().drain(..).collect();
            let mut loads = self.images.loads.borrow_mut();
            for key in asks {
                loads.remove(&key);
            }
            return;
        }
        let grown: Vec<(String, usize)> = self.transcripts.iter()
            .filter(|(agent, t)| self.images.rows_seen.get(*agent) != Some(&t.rows.len()))
            .map(|(agent, t)| (agent.clone(), t.rows.len())).collect();
        for (agent, rows) in grown {
            self.images.rows_seen.insert(agent.clone(), rows);
            self.images.ask_again(&agent);
        }
        let asks: Vec<(String, String)> = self.images.asks.borrow_mut().drain(..).collect();
        for key in asks {
            let unless = match self.images.loads.borrow().get(&key) {
                Some(Load::Loaded { version, .. }) => version.clone(),
                _ => None,
            };
            // A file on another server comes from that server, read by its absolute path.
            let other = server_of(&key.0).map(str::to_owned);
            let endpoint = match &other {
                None => self.endpoint.clone(),
                Some(server) => match crate::directory::endpoint_of(server) {
                    Some(endpoint) => endpoint,
                    None => {
                        self.on_image(key, Err(format!("this app is not connected to a server {server}")), cx);
                        continue;
                    }
                },
            };
            let cwd = (other.is_none() && !key.0.is_empty()).then(|| key.0.clone());
            let ask = wheel_proto::fetch::Ask { path: key.1.clone(), cwd, unless, range: None, pane: None, any: false };
            self.images.fetching.insert(key.clone());
            let connection = self.images.connection;
            let (done, answer) = futures::channel::oneshot::channel();
            if is_video(&ask.path) {
                let daemon = endpoint.daemon();
                std::thread::spawn(move || done.send(file_poster(&endpoint, &daemon, ask)));
            } else {
                std::thread::spawn(move || done.send(endpoint.fetch(&ask)));
            }
            cx.spawn(async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    if this.images.connection == connection {
                        this.on_image(key, answer, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// wheeld's answer to the image `key`.
    fn on_image(&mut self, key: (String, String), answer: Result<wheel_proto::fetch::Reply, String>, cx: &mut Context<Self>) {
        self.images.fetching.remove(&key);
        // The file is still the one drawn: nothing was sent and nothing changes.
        if matches!(&answer, Ok(reply) if reply.status == 304) {
            return;
        }
        let load = loaded(&key.1, answer);
        // The same answer again (a re-ask after a row) changes nothing a reply draws.
        if self.images.loads.borrow().get(&key).is_some_and(|old| same(old, &load)) {
            return;
        }
        let kind = if key.0.is_empty() { "page" } else { "chat" };
        match &load {
            Load::Loaded { bytes, width, height, .. } => self.log(format!("{kind} image {} in {}: {width}x{height}, {bytes} bytes", key.1, key.0)),
            Load::Failed { error, .. } => self.log(format!("{kind} image {} in {}: {error}", key.1, key.0)),
            Load::Waiting => {}
        }
        // The row grows to the picture's height: the columns reading paths from its directory are measured again.
        self.links.moved_in(&key.0);
        let replaced = self.images.put(key, load);
        release(replaced, cx);
        // A plugin page drawing the file lays out again.
        self.plugins.mark_all();
    }
}

/// A video on wheeld's machine as the picture of its first frame. One byte is asked for first: it
/// names the file's path and version, and an unchanged file makes no new frame.
fn file_poster(endpoint: &Endpoint, daemon: &wheel_gpui_core::native::Daemon, mut ask: wheel_proto::fetch::Ask) -> Result<wheel_proto::fetch::Reply, String> {
    ask.range = Some((0, 0));
    let probe = endpoint.fetch(&ask)?;
    if probe.status != 206 {
        return Ok(probe);
    }
    let body = crate::appkit::video::poster(&ask.path, Some(daemon), ask.cwd.clone())?;
    Ok(wheel_proto::fetch::Reply { status: 200, mime: Some("image/png".into()), body, ..probe })
}

/// The web video at `url` as the picture of its first frame.
fn web_poster(url: &str) -> Result<wheel_proto::fetch::Reply, String> {
    let body = crate::appkit::video::poster(url, None, None)?;
    Ok(wheel_proto::fetch::Reply { status: 200, path: None, mime: Some("image/png".into()), etag: None, total: None, body })
}

/// The largest web image fetched, in bytes.
const WEB_LIMIT: u64 = 20 * 1024 * 1024;

/// The web image at `url`, as wheeld would answer for a file.
fn fetch_web(url: &str) -> Result<wheel_proto::fetch::Reply, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(30))).build().into();
    let response = agent.get(url).call().map_err(|e| e.to_string())?;
    let named = response.body().mime_type().map(str::to_owned);
    let body = response.into_body().with_config().limit(WEB_LIMIT).read_to_vec().map_err(|e| e.to_string())?;
    // Hosts name pictures wrongly (`binary/octet-stream`, `image/jpg`), so the bytes say what they are.
    let mime = image::guess_format(&body).ok().map(|f| f.to_mime_type().to_owned()).or(named);
    Ok(wheel_proto::fetch::Reply { status: 200, path: None, mime, etag: None, total: None, body })
}

/// One part of a sent message: words, or an attached picture's path.
#[derive(Debug, PartialEq)]
enum Part {
    Text(String),
    Picture(String),
}

const PICTURE_EXTENSIONS: [&str; 10] = ["png", "jpg", "jpeg", "gif", "webp", "svg", "heic", "mp4", "m4v", "mov"];

/// `text` with each line that is only a backticked path to a picture split out (the composer
/// puts an attachment's path after the message that way); other backticked lines lose their quotes.
fn split_attachments(text: &str) -> Vec<Part> {
    let mut parts: Vec<Part> = vec![];
    for line in text.split('\n') {
        let path = line.trim().strip_prefix('`').and_then(|l| l.strip_suffix('`')).filter(|p| p.starts_with('/') && !p.contains('`'));
        let picture = path.filter(|p| p.rsplit_once('.').is_some_and(|(_, e)| PICTURE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())));
        match (picture, parts.last_mut()) {
            (Some(p), _) => parts.push(Part::Picture(p.to_owned())),
            (None, Some(Part::Text(t))) => {
                t.push('\n');
                t.push_str(path.unwrap_or(line));
            }
            (None, _) => parts.push(Part::Text(path.unwrap_or(line).to_owned())),
        }
    }
    parts.into_iter().filter_map(|p| match p {
        Part::Text(t) => Some(t.trim_matches('\n')).filter(|t| !t.is_empty()).map(|t| Part::Text(t.to_owned())),
        picture => Some(picture),
    }).collect()
}

impl Client {
    /// A sent message's bubble content: its words (pane references as chips) and each attached
    /// picture drawn, never the backticked path.
    pub(super) fn user_content(&self, agent: &str, text: &str, texts: &mut Texts, cx: &mut Context<Client>) -> gpui::Div {
        let mut column = div().flex().flex_col().gap_1();
        for part in split_attachments(text) {
            column = match part {
                Part::Text(words) => column.child(self.history_pieces(agent, &words, texts, cx)
                    .unwrap_or_else(|| div().child(texts.linked("user", &words, crate::racks::TEXT_PRIMARY, |t| self.linked_text(agent, t))))),
                Part::Picture(path) => column.child(image_el(&path, "", texts)),
            };
        }
        column
    }
}

pub(super) use wheel_views::chat::image_el;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backticked_picture_path_is_a_picture_and_other_paths_lose_their_quotes() {
        let text = "see\n\n`/a b/Screen.PNG`\n`/a/notes.txt`\n`/c.jpg`";
        assert_eq!(split_attachments(text), vec![Part::Text("see".into()), Part::Picture("/a b/Screen.PNG".into()), Part::Text("/a/notes.txt".into()), Part::Picture("/c.jpg".into())]);
    }
}
