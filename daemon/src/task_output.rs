//! The output of an agent's running background tasks: the file Claude Code names for a task,
//! watched for writes, or the deltas Codex streams, held in memory. It fills each task's last
//! lines, size and time of last output for the footer, and reads the whole recent output for
//! `task_output`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use notify::{RecursiveMode, Watcher};
use wheel_proto::BackgroundTask;

use crate::program_status::{percent_of, Event, Scanner};

/// Lines of output a task shows in the footer.
pub const TAIL_LINES: usize = 8;
/// The most output `task_output` returns, and the most a streamed task keeps.
pub const KEEP_BYTES: usize = 256 * 1024;
/// How far back a tail read reaches for its lines before it gives up looking for more.
const TAIL_REACH: u64 = 64 * 1024;

/// Output held in memory for a task whose agent streams it.
#[derive(Default)]
struct Streamed {
    text: String,
    bytes: u64,
    last_ms: Option<u64>,
    truncated: bool,
}

/// A task's progress codes (`OSC 9;4`), read once each as its output arrives.
#[derive(Default)]
struct Progress {
    scanner: Scanner,
    percent: Option<u8>,
    /// How much of the task's output file has been read.
    read: u64,
}

impl Progress {
    fn feed(&mut self, task: &str, bytes: &[u8]) {
        let mut events = Vec::new();
        self.scanner.feed(bytes, &mut events);
        let before = self.percent;
        for event in events {
            if let Event::Progress(state, value) = event {
                self.percent = percent_of(state, value);
            }
        }
        if self.percent != before {
            tracing::info!(task, percent = ?self.percent, "background task percent");
        }
    }

    /// Read what the output file gained since the last call; a file that shrank is read anew.
    fn follow(&mut self, task: &str, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.read {
            *self = Progress::default();
        }
        file.seek(SeekFrom::Start(self.read))?;
        let mut chunk = vec![0; 64 * 1024];
        loop {
            let n = file.read(&mut chunk)?;
            if n == 0 {
                return Ok(());
            }
            self.read += n as u64;
            self.feed(task, &chunk[..n]);
        }
    }
}

/// Every running task's output for one agent.
#[derive(Default)]
pub struct TaskOutputs {
    streamed: HashMap<String, Streamed>,
    /// What each task has said about how far along it is.
    progress: HashMap<String, Progress>,
    /// The directories watched for the named output files, each with its watcher.
    watched: HashMap<PathBuf, crate::fswatch::Handle>,
}

impl TaskOutputs {
    /// Match the watches and buffers to the running tasks: a directory holding a task's output
    /// file is watched, and whatever no running task needs is dropped. `changed` is called from the
    /// watcher's thread on every write in a watched directory.
    pub fn sync(&mut self, tasks: &[BackgroundTask], changed: impl Fn() + Clone + Send + 'static) {
        self.streamed.retain(|id, _| tasks.iter().any(|t| &t.id == id));
        self.progress.retain(|id, _| tasks.iter().any(|t| &t.id == id));
        let dirs: Vec<PathBuf> = tasks
            .iter()
            .filter_map(|t| t.output_path.as_deref())
            .filter_map(|p| Path::new(p).parent().map(Path::to_path_buf))
            .collect();
        self.watched.retain(|dir, _| dirs.contains(dir));
        for dir in dirs {
            if self.watched.contains_key(&dir) {
                continue;
            }
            let ping = changed.clone();
            let made = crate::fswatch::watcher(move |event: notify::Result<notify::Event>| {
                if event.is_ok() {
                    ping();
                }
            });
            match made {
                Ok(mut watcher) => match watcher.watch(&dir, RecursiveMode::NonRecursive) {
                    Ok(()) => {
                        tracing::info!(dir = %dir.display(), "watching task output");
                        self.watched.insert(dir, watcher);
                    }
                    Err(e) => tracing::warn!(dir = %dir.display(), error = %e, "cannot watch task output"),
                },
                Err(e) => tracing::warn!(error = %e, "cannot make a task output watcher"),
            }
        }
    }

    /// Take output the agent streamed for task `id`.
    pub fn append(&mut self, id: &str, chunk: &str) {
        self.progress.entry(id.to_string()).or_default().feed(id, chunk.as_bytes());
        let held = self.streamed.entry(id.to_string()).or_default();
        held.text.push_str(chunk);
        held.bytes += chunk.len() as u64;
        held.last_ms = Some(now_ms());
        if held.text.len() > KEEP_BYTES {
            let mut cut = held.text.len() - KEEP_BYTES;
            while !held.text.is_char_boundary(cut) {
                cut += 1;
            }
            held.text.drain(..cut);
            held.truncated = true;
        }
    }

    /// Fill each task's last lines, size, time of last output, percentage and read error from its
    /// output.
    pub fn fill(&mut self, tasks: &mut [BackgroundTask]) {
        for task in tasks {
            if let Some(held) = self.streamed.get(&task.id) {
                task.tail = last_lines(&held.text, TAIL_LINES);
                task.output_bytes = held.bytes;
                task.last_output_ms = held.last_ms;
            } else if let Some(path) = task.output_path.as_deref() {
                let progress = self.progress.entry(task.id.clone()).or_default();
                let read = tail_file(Path::new(path)).and_then(|tail| {
                    if tail.is_some() {
                        progress.follow(&task.id, Path::new(path))?;
                    }
                    Ok(tail)
                });
                match read {
                    Ok(Some((tail, bytes, last_ms))) => {
                        task.tail = tail;
                        task.output_bytes = bytes;
                        task.last_output_ms = last_ms;
                        task.output_error = None;
                    }
                    // Not written yet: the agent makes the file when the task first prints.
                    Ok(None) => {}
                    Err(e) => {
                        tracing::debug!(task = %task.id, path, error = %e, "task output unreadable");
                        task.output_error = Some(format!("cannot read {path}: {e}"));
                    }
                }
            }
            task.percent = self.progress.get(&task.id).and_then(|p| p.percent);
        }
    }

    /// The task's recent output, its last `KEEP_BYTES`, and whether earlier output was left out.
    pub fn read(&self, task: &BackgroundTask) -> Result<(String, bool), String> {
        if let Some(held) = self.streamed.get(&task.id) {
            return Ok((clean(&held.text), held.truncated));
        }
        let path = task.output_path.as_deref().ok_or("the agent named no output file for this task")?;
        let (raw, truncated) = match File::open(path).and_then(|mut file| read_end(&mut file, KEEP_BYTES as u64)) {
            Ok(end) => (end.text, end.truncated),
            // Not written yet: the agent makes the file when the task first prints.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), false),
            Err(e) => return Err(format!("cannot read {path}: {e}")),
        };
        Ok((clean(&raw), truncated))
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// A file's last lines, its size and its last write in ms since the epoch.
type Tail = (Vec<String>, u64, Option<u64>);

/// The file's last lines, size and time of last write; none while it does not exist.
fn tail_file(path: &Path) -> std::io::Result<Option<Tail>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let end = read_end(&mut file, TAIL_REACH)?;
    let last_ms = (end.bytes > 0)
        .then(|| file.metadata().and_then(|m| m.modified()).ok())
        .flatten()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    Ok(Some((last_lines(&end.text, TAIL_LINES), end.bytes, last_ms)))
}

/// The end of a file, as one read of it found it.
struct FileEnd {
    text: String,
    /// The file's size where the read stopped, so it always matches the end of `text`.
    bytes: u64,
    /// Whether anything before `text` was left out.
    truncated: bool,
}

/// The last `reach` bytes of the file, read by seeking from its end, never the whole file.
fn read_end(file: &mut File, reach: u64) -> std::io::Result<FileEnd> {
    let len = file.metadata()?.len();
    let start = len.saturating_sub(reach);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    file.take(reach).read_to_end(&mut buf)?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        // The first line was cut where the read began.
        if let Some(at) = text.find('\n') {
            text.drain(..=at);
        }
    }
    Ok(FileEnd { text, bytes: start + buf.len() as u64, truncated: start > 0 })
}

/// The output as it reads on a terminal: escape sequences dropped, and a carriage return
/// starting the line over, so a progress bar shows only its latest state.
pub fn clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut line = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // CSI: ESC [ params final; OSC: ESC ] ... BEL or ESC \; a character set: ESC ( B
                // and its kin; others: one char. A line break after ESC stays.
                match chars.peek() {
                    Some('[') => {
                        chars.next();
                        for c in chars.by_ref() {
                            if ('@'..='~').contains(&c) {
                                break;
                            }
                        }
                    }
                    Some(']') => {
                        chars.next();
                        while let Some(c) = chars.next() {
                            if c == '\u{7}' {
                                break;
                            }
                            if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                                chars.next();
                                break;
                            }
                        }
                    }
                    Some('(' | ')' | '*' | '+') => {
                        chars.next();
                        chars.next();
                    }
                    Some('\n') | None => {}
                    Some(_) => {
                        chars.next();
                    }
                }
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => line.clear(),
            '\n' => {
                out.push_str(&line);
                out.push('\n');
                line.clear();
            }
            c if c.is_control() && c != '\t' => {}
            c => line.push(c),
        }
    }
    out.push_str(&line);
    out
}

/// The last `n` lines with text, oldest first; a final line with no newline yet counts.
fn last_lines(raw: &str, n: usize) -> Vec<String> {
    let text = clean(raw);
    let mut lines: Vec<String> = text.lines().rev().filter(|l| !l.trim().is_empty()).take(n).map(String::from).collect();
    lines.reverse();
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_go_and_a_carriage_return_keeps_the_latest_progress() {
        let raw = "\u{1b}[32mok\u{1b}[0m one\nfetch 10%\rfetch 55%\rfetch 100%\npartial";
        assert_eq!(clean(raw), "ok one\nfetch 100%\npartial");
        assert_eq!(last_lines(raw, 2), vec!["fetch 100%", "partial"]);
        assert_eq!(clean("\u{1b}(Bplain\u{1b}\nnext"), "plain\nnext");
    }

    #[test]
    fn a_tail_reads_only_the_end_and_names_size_and_time() {
        let dir = crate::test_support::scratch();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.output");
        let body: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&path, &body).unwrap();
        let (tail, bytes, last) = tail_file(&path).unwrap().unwrap();
        assert_eq!(tail.len(), TAIL_LINES);
        assert_eq!(tail.last().unwrap(), "line 19999");
        assert_eq!(bytes, body.len() as u64);
        assert!(last.is_some());
        let FileEnd { text, truncated, .. } = read_end(&mut File::open(&path).unwrap(), 100).unwrap();
        assert!(truncated);
        assert!(text.ends_with("line 19999\n"));
        assert!(text.starts_with("line "), "the cut first line is dropped: {text:?}");
        assert_eq!(tail_file(&dir.join("missing")).unwrap(), None);
    }

    #[test]
    fn a_tail_read_while_the_file_grows_names_the_size_of_the_lines_it_read() {
        let dir = crate::test_support::scratch();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("grows.output");
        let body: String = (0..20_000).map(|n| format!("line {n:06}\n")).collect();
        let (first, rest) = body.split_at("line 000000\n".len());
        std::fs::write(&path, first).unwrap();
        let writer = std::thread::spawn({
            let (path, rest) = (path.clone(), rest.to_owned());
            move || {
                let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
                for line in rest.split_inclusive('\n') {
                    std::io::Write::write_all(&mut file, line.as_bytes()).unwrap();
                }
            }
        });
        while !writer.is_finished() {
            let (tail, bytes, _) = tail_file(&path).unwrap().unwrap();
            // A read can end inside a line whose write is half done; the size ends there too.
            assert_eq!(tail, last_lines(&body[..bytes as usize], TAIL_LINES));
        }
        writer.join().unwrap();
    }

    #[test]
    fn a_streamed_task_keeps_its_last_bytes_and_fills_its_tail() {
        let mut outputs = TaskOutputs::default();
        let mut tasks = vec![BackgroundTask { id: "i1".into(), ..Default::default() }];
        outputs.append("i1", "a\nb\n");
        outputs.append("i1", "c");
        outputs.fill(&mut tasks);
        assert_eq!(tasks[0].tail, vec!["a", "b", "c"]);
        assert_eq!(tasks[0].output_bytes, 5);
        assert!(tasks[0].last_output_ms.is_some());
        outputs.append("i1", &"x".repeat(KEEP_BYTES));
        let (text, truncated) = outputs.read(&tasks[0]).unwrap();
        assert!(truncated);
        assert_eq!(text.len(), KEEP_BYTES);
    }

    #[test]
    fn a_task_reports_the_percentage_of_its_last_progress_code() {
        let mut outputs = TaskOutputs::default();
        let mut tasks = vec![BackgroundTask { id: "i1".into(), ..Default::default() }];
        // Streamed, with a code cut between two chunks.
        outputs.append("i1", "\u{1b}]9;4;1;");
        outputs.append("i1", "7\u{7}frame 7\n");
        outputs.fill(&mut tasks);
        assert_eq!((tasks[0].percent, tasks[0].tail.clone()), (Some(7), vec!["frame 7".to_owned()]));

        let dir = crate::test_support::scratch();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.output");
        let mut body = "\u{1b}]9;4;1;30\u{7}go\n".to_owned();
        std::fs::write(&path, &body).unwrap();
        let mut tasks = vec![BackgroundTask { id: "f".into(), output_path: Some(path.display().to_string()), ..Default::default() }];
        outputs.fill(&mut tasks);
        assert_eq!(tasks[0].percent, Some(30));
        // More than a tail read between two reads: the code is still seen.
        body.push_str("\u{1b}]9;4;1;80\u{7}");
        body.push_str(&"x\n".repeat(TAIL_REACH as usize));
        std::fs::write(&path, &body).unwrap();
        outputs.fill(&mut tasks);
        assert_eq!(tasks[0].percent, Some(80));
        // Removed, then far behind the end: it stays removed.
        body.push_str("\u{1b}]9;4;0\u{7}");
        body.push_str(&"x\n".repeat(TAIL_REACH as usize));
        std::fs::write(&path, &body).unwrap();
        outputs.fill(&mut tasks);
        assert_eq!(tasks[0].percent, None);
        outputs.sync(&[], || {});
        assert!(outputs.progress.is_empty(), "forgotten with the task");
    }

    #[test]
    fn an_unreadable_output_file_is_said_on_the_task() {
        let mut outputs = TaskOutputs::default();
        let dir = crate::test_support::scratch();
        std::fs::create_dir_all(&dir).unwrap();
        // A directory where the file should be: it exists and cannot be read as one.
        let mut tasks = vec![BackgroundTask { id: "t".into(), output_path: Some(dir.display().to_string()), ..Default::default() }];
        outputs.fill(&mut tasks);
        assert!(tasks[0].output_error.as_deref().unwrap().starts_with("cannot read"), "{:?}", tasks[0].output_error);
        let missing = BackgroundTask { id: "m".into(), output_path: Some(dir.join("not-yet").display().to_string()), ..Default::default() };
        assert_eq!(outputs.read(&missing).unwrap(), (String::new(), false));
    }
}
