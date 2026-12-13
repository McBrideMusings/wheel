//! A reply's inline images, the port of WheelUI's `ChatImageLoader`: a Markdown image of a file
//! is fetched from wheeld (`GET /file`, read against the agent's directory, so the file is the one
//! on the daemon's machine) and drawn at its own size up to 220 points tall; a click opens the file
//! beside the chat as a click on a link to it does. A web image stays a link to its page. `/state`
//! lists every image a reply drew under `chat_images`, by agent.
use super::*;
use crate::chat_links::Target;
use std::sync::Arc;

pub use wheel_plugin_view::images::*;

impl Client {
    /// Fetch from wheeld the images the last frame found.
    pub(super) fn ask_images(&mut self, cx: &mut Context<Self>) {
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
            let ask = wheel_proto::fetch::Ask { path: key.1.clone(), cwd: (!key.0.is_empty()).then(|| key.0.clone()), unless, range: None, pane: None, any: false };
            self.images.fetching.insert(key.clone());
            let (endpoint, connection) = (self.endpoint.clone(), self.images.connection);
            let (done, answer) = futures::channel::oneshot::channel();
            std::thread::spawn(move || done.send(endpoint.fetch(&ask)));
            cx.spawn(async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    if this.images.connection == connection {
                        this.on_image(key, answer);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// wheeld's answer to the image `key`.
    fn on_image(&mut self, key: (String, String), answer: Result<wheel_proto::fetch::Reply, String>) {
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
        self.images.loads.borrow_mut().insert(key, load);
        // A plugin page drawing the file lays out again.
        self.plugins.mark_all();
    }
}

/// What the image asked for as `asked` shows after `answer`.
fn loaded(asked: &str, answer: Result<wheel_proto::fetch::Reply, String>) -> Load {
    let failed = |path: String, error: String| Load::Failed { path, error };
    let reply = match answer {
        Ok(reply) => reply,
        Err(error) => return failed(asked.to_owned(), error),
    };
    let path = reply.path.clone().unwrap_or_else(|| asked.to_owned());
    if reply.status != 200 {
        return failed(path, reply.error());
    }
    let read = format_of(reply.mime.as_deref()).and_then(|format| size_of(format, &reply.body).map(|size| (format, size)));
    let Some((format, (width, height))) = read else {
        return failed(path, "Cannot read the image".into());
    };
    let bytes = reply.body.len();
    Load::Loaded { path, image: Arc::new(gpui::Image::from_bytes(format, reply.body)), width, height, bytes, version: reply.etag }
}

/// One part of a sent message: words, or an attached picture's path.
#[derive(Debug, PartialEq)]
enum Part {
    Text(String),
    Picture(String),
}

const PICTURE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "svg", "heic"];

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
                Part::Text(words) => column.child(self.history_pieces(&words, |piece| texts.inline("user", &self.linked_text(agent, piece), crate::racks::TEXT_PRIMARY), cx)
                    .unwrap_or_else(|| texts.inline("user", &self.linked_text(agent, &words), crate::racks::TEXT_PRIMARY))),
                Part::Picture(path) => column.child(image_el(&path, "", texts, cx)),
            };
        }
        column
    }
}

/// The element a reply's image draws: the picture, a click on it opening the file beside the
/// chat, or a line saying why there is none. A web image is its alt text linked to its page.
pub(super) fn image_el(src: &str, alt: &str, texts: &mut Texts, cx: &mut Context<Client>) -> gpui::Div {
    let Some(path) = file_of(src) else {
        let text = if alt.is_empty() { src.to_owned() } else { alt.to_owned() };
        let runs = vec![crate::markdown::Run { range: 0..text.len(), mark: Mark { link: Some(src.to_owned()), ..Mark::default() } }];
        return div().child(texts.styled("reply", &text, &runs, crate::racks::TEXT_PRIMARY, None, false));
    };
    match texts.images.shown(&texts.agent, texts.row, &texts.dir, &path) {
        Load::Loaded { path: full, image, width, height, .. } => {
            let (w, h) = fitted(width, height);
            let (agent, address) = (texts.agent.clone(), Target::File { path: full, line: None }.address());
            div().child(div().id(gpui::ElementId::Name(format!("chat-image-{}-{}-{src}", texts.agent, texts.row).into())).cursor_pointer()
                .when(!alt.is_empty(), |d| d.tooltip(crate::tooltip::tip(alt)))
                .child(gpui::img(source(image)).w(px(w)).h(px(h)).max_w_full().object_fit(gpui::ObjectFit::Contain))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_link(&agent, &address, super::links::held(&e.modifiers), cx);
                    cx.notify();
                })))
        }
        Load::Failed { error, .. } => div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("\u{1F5BC} {error}")),
        Load::Waiting => div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(if alt.is_empty() { "Loading image\u{2026}".to_owned() } else { format!("Loading {alt}\u{2026}") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backticked_picture_path_is_a_picture_and_other_paths_lose_their_quotes() {
        let text = "see\n\n`/a b/Screen.PNG`\n`/a/notes.txt`\n`/c.jpg`";
        assert_eq!(split_attachments(text), vec![Part::Text("see".into()), Part::Picture("/a b/Screen.PNG".into()), Part::Text("/a/notes.txt".into()), Part::Picture("/c.jpg".into())]);
    }
}
