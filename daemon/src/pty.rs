//! One terminal: a shell on a PTY, the screen it draws, and a broadcast of what comes next.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::thread::JoinHandleExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Condvar, Mutex};

use anyhow::{Context, Result};
use base64::Engine;
use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::screen::Screen;
use ghostty_vt::terminal::{Mode, Options, Terminal};
use portable_pty::{native_pty_system, ChildKiller, MasterPty, PtySize};
use tokio::sync::{broadcast, oneshot};
use wheel_proto::TermInfo;

use crate::posix_spawn::Spawn;
use crate::shell::Launch;
use wheel_proto::{TermEnd, TermEndHow};

/// Lines of history the daemon's copy of a screen keeps above it.
pub const SCROLLBACK_LINES: usize = 10_000;

/// Called with a terminal's title each time its program sets a different one (OSC 0 or 2), after
/// `clean_title`; None when the program clears it.
pub(crate) type OnTitle = Box<dyn Fn(Option<String>) + Send>;

/// Called each time what the terminal's programs report (OSC 7501, OSC 9;4) comes to a different
/// pane status: [`Term::program_status`] has the new one.
pub(crate) type OnStatus = Box<dyn Fn() + Send + Sync>;

/// Bytes of shell output that may wait for the screen thread. Past this the reader blocks, the
/// PTY fills, and the shell stalls until the screen thread catches up.
const SCREEN_BACKLOG_BYTES: usize = 1024 * 1024;

/// How much output is queued for the screen thread. Only the reader waits on it: resize, attach
/// and exit go through the same queue without counting, so they never block a caller.
struct Backlog {
    queued: Mutex<usize>,
    drained: Condvar,
    closed: AtomicBool,
}

impl Backlog {
    fn new() -> Arc<Backlog> {
        Arc::new(Backlog {
            queued: Mutex::new(0),
            drained: Condvar::new(),
            closed: AtomicBool::new(false),
        })
    }

    /// Wait for room, then count `n` more bytes. Returns at once once the screen thread is gone.
    fn reserve(&self, n: usize) {
        let mut queued = self.queued.lock().unwrap();
        while *queued >= SCREEN_BACKLOG_BYTES && !self.closed.load(Ordering::SeqCst) {
            queued = self.drained.wait(queued).unwrap();
        }
        *queued += n;
    }

    fn release(&self, n: usize) {
        let mut queued = self.queued.lock().unwrap();
        *queued = queued.saturating_sub(n);
        self.drained.notify_all();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _guard = self.queued.lock().unwrap();
        self.drained.notify_all();
    }
}

#[derive(Clone, Debug)]
pub enum TermEvent {
    Output(Arc<[u8]>),
    Exited(Option<u32>),
}

/// What an attach sees, taken at one instant: output that redraws the screen as it is now (or,
/// for a resume, the output written since the position asked for), the exit status if the shell
/// already ended, and a receiver for everything after.
pub struct Attachment {
    pub replay: Vec<u8>,
    /// Whether `replay` is the output since the asked position rather than a redraw of the screen.
    pub resumed: bool,
    /// Where the output stands at the end of `replay`: live output continues from here.
    pub at: Position,
    pub exited: Option<Option<u32>>,
    pub rx: broadcast::Receiver<TermEvent>,
}

/// A place in one screen's output: `epoch` names the screen (a new one each time the screen thread
/// starts, so a position from before a re-exec never matches), `offset` the bytes written before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub epoch: u64,
    pub offset: u64,
}

/// Output kept for a resume: a client that lost its stream gets only what it missed.
const RECENT_KEEP: usize = 1 << 20;

/// The output this screen wrote most recently, by position.
struct Recent {
    epoch: u64,
    start: u64,
    chunks: std::collections::VecDeque<Arc<[u8]>>,
    len: usize,
}

impl Recent {
    fn new() -> Self {
        let mut epoch = [0u8; 8];
        let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut epoch);
        Recent { epoch: u64::from_le_bytes(epoch), start: 0, chunks: Default::default(), len: 0 }
    }

    fn push(&mut self, bytes: Arc<[u8]>) {
        self.len += bytes.len();
        self.chunks.push_back(bytes);
        while self.len > RECENT_KEEP && self.chunks.len() > 1 {
            let old = self.chunks.pop_front().expect("more than one chunk");
            self.len -= old.len();
            self.start += old.len() as u64;
        }
    }

    fn at(&self) -> Position {
        Position { epoch: self.epoch, offset: self.start + self.len as u64 }
    }

    /// The output written since `from`, when it is still held.
    fn since(&self, from: Position) -> Option<Vec<u8>> {
        let end = self.start + self.len as u64;
        if from.epoch != self.epoch || from.offset < self.start || from.offset > end {
            return None;
        }
        let mut skip = (from.offset - self.start) as usize;
        let mut out = Vec::with_capacity((end - from.offset) as usize);
        for chunk in &self.chunks {
            if skip >= chunk.len() {
                skip -= chunk.len();
                continue;
            }
            out.extend_from_slice(&chunk[skip..]);
            skip = 0;
        }
        Some(out)
    }
}

/// How [`Term::read_text`] ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReadEnd {
    /// The text it waited for appeared.
    Matched,
    /// The time ran out.
    TimedOut,
    /// The shell ended first, with this status.
    Exited(Option<u32>),
}

/// Work for the thread that owns the screen. Output, exit and attach go through it in order, so
/// an attach never misses or repeats a byte and never misses the exit.
enum ScreenMsg {
    /// Text wheeld puts on the screen itself.
    Notice(Vec<u8>),
    Output(Vec<u8>),
    Resize(u16, u16),
    Exited(Option<u32>),
    /// With whole lines or as a terminal draws it (see [`replay`]), or the output since a
    /// position when it is still held.
    Attach(oneshot::Sender<Attachment>, bool, Option<Position>),
    /// The screen encoded whole (`ghostty_vt::snapshot`), and the exit status if the shell ended.
    Freeze(std_mpsc::Sender<FrozenScreen>),
}

/// The screen encoded whole, and the exit status if the shell ended.
type FrozenScreen = (ghostty_vt::error::Result<Vec<u8>>, Option<Option<u32>>);

/// What the reader thread runs once the PTY closes: wait for the shell and say how it ended.
type Wait = Box<dyn FnOnce() -> Option<TermEnd> + Send>;

/// How [`Term::freeze`] stops the reader thread: the flag it reads between reads, whether it has
/// stopped, and its handle, kept unjoined so its thread id stays valid to signal.
#[derive(Default)]
struct ReaderStop {
    stop: Arc<AtomicBool>,
    /// The PTY closed: the reader read its last byte and is waiting for the shell to exit.
    eof: Arc<AtomicBool>,
    done: Arc<(Mutex<bool>, Condvar)>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Everything [`Term::start`] starts a terminal's threads from.
struct Start {
    id: String,
    pid: Option<u32>,
    cwd: String,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// None when the shell has already ended.
    wait: Option<Wait>,
    cols: u16,
    rows: u16,
    /// The screen an earlier wheeld drew, encoded; None for a new, empty one.
    screen: Option<Vec<u8>>,
    kept: Kept,
}

/// What the person has typed into a terminal and not sent.
#[derive(Default)]
struct Typing {
    draft: crate::draft::Draft,
    /// Some while a message is being pasted and submitted: what the person types meanwhile, which
    /// goes in after it.
    behind: Option<std::collections::VecDeque<Vec<u8>>>,
    /// That message is in the composer and not submitted.
    pasted: bool,
}

impl Typing {
    fn keep(&mut self, bytes: &[u8]) -> bool {
        match &mut self.behind {
            Some(behind) if !behind.is_empty() || self.draft.typing(bytes) => {
                behind.push_back(bytes.to_vec());
                true
            }
            _ => false,
        }
    }
}

/// What a terminal an earlier wheeld ran carries over besides its screen.
#[derive(Default)]
struct Kept {
    title: Option<String>,
    exited: Option<Option<u32>>,
    job_seen: bool,
    records: crate::program_status::Records,
    draft: crate::draft::Draft,
    started: Option<std::time::Instant>,
}

/// One terminal as [`Term::freeze`] leaves it for the next wheeld, in the handoff file.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Frozen {
    pub id: String,
    /// The PTY master, open across the exec.
    pub fd: RawFd,
    pub pid: Option<u32>,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    pub title: Option<String>,
    /// Some once the shell has ended, with its exit status.
    pub exited: Option<Option<u32>>,
    pub job_seen: bool,
    pub age_ms: u64,
    pub records: crate::program_status::Records,
    /// Whether the person may have a draft there; None from a wheeld that kept no track of it.
    #[serde(default)]
    pub draft: Option<bool>,
    /// `ghostty_vt::snapshot::encode` of the screen, base64.
    pub screen: String,
}

pub struct Term {
    pub id: String,
    pub pid: Option<u32>,
    pub cwd: String,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    input: std_mpsc::Sender<Vec<u8>>,
    screen: std_mpsc::Sender<ScreenMsg>,
    exited: AtomicBool,
    /// How the process ended, once it has.
    end: Mutex<Option<TermEnd>>,
    started: std::time::Instant,
    /// Set once a program other than the shell has held this terminal's foreground, read as the
    /// output arrives. A pane told to resume an agent forgets it once that has happened and the
    /// agent is not running, rather than after a new shell's grace period.
    job_seen: AtomicBool,
    /// The title the program last set, after `clean_title`: a pane that takes this terminal
    /// after the program set it reads it here.
    title: Mutex<Option<String>>,
    /// What the terminal's programs reported about themselves, in band.
    status: Mutex<crate::program_status::Records>,
    typing: Mutex<Typing>,
    /// An earlier wheeld started it.
    adopted: bool,
    /// Told when the person's draft is gone.
    pub(crate) draft_gone: tokio::sync::Notify,
    on_status: OnStatus,
    reader: ReaderStop,
}

impl Term {
    pub fn title(&self) -> Option<String> {
        self.title.lock().unwrap().clone()
    }

    /// Start `launch`'s program, else the user's login shell, on a new PTY. Blocking: call from a
    /// blocking context.
    pub(crate) fn spawn(
        id: String,
        cwd: String,
        launch: Launch,
        (cols, rows): (u16, u16),
        (on_title, on_status): (OnTitle, OnStatus),
        wheeld: &Path,
    ) -> Result<Arc<Term>> {
        let mut cmd = match launch.program {
            Some(program) => {
                let path = match launch.env.iter().rev().find(|(key, _)| key == "PATH") {
                    Some((_, path)) => path.into(),
                    None => std::env::var_os("PATH").unwrap_or_default(),
                };
                let found = crate::posix_spawn::resolve(&program, &path, Path::new(&cwd))
                    .with_context(|| format!("spawn terminal process: no program {program} on PATH {}", path.to_string_lossy()))?;
                let mut cmd = Spawn::new(found);
                cmd.arg0(program).args(&launch.args);
                cmd
            }
            None => login_shell(launch.env.iter().rev().find(|(key, _)| key == "SHELL").map(|(_, v)| v.as_str())),
        };
        // A pane learns its space from the daemon; one inherited from a daemon started in an
        // older pane would name a space the pane may have left, and so would its directory.
        cmd.env_remove("WHEEL_SPACE");
        cmd.env_remove("WHEEL_SPACE_DIR");
        for (key, value) in &launch.env {
            cmd.env(key, value);
        }
        Term::spawn_with(id, cwd, cmd, (cols, rows), (on_title, on_status), wheeld)
    }

    fn spawn_with(
        id: String,
        cwd: String,
        mut cmd: Spawn,
        (cols, rows): (u16, u16),
        callbacks: (OnTitle, OnStatus),
        wheeld: &Path,
    ) -> Result<Arc<Term>> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("open pty")?;
        // A directory that is gone starts the shell at home.
        match Path::new(&cwd).is_dir() {
            true => cmd.current_dir(&cwd),
            false => cmd.current_dir(std::env::var_os("HOME").unwrap_or_else(|| "/".into())),
        };
        cmd.env("TERM", "xterm-256color");
        let tty = pair.master.tty_name().context("the PTY has no name")?;
        let child = cmd.spawn_on(&tty, wheeld).context("spawn terminal process")?;
        drop(pair.slave);
        let pid = Some(child.id());
        let killer = Box::new(PidKiller(pid));
        let child = child.id();
        let wait: Wait = Box::new(move || wait_end(child));
        Term::start(
            Start {
                id,
                pid,
                cwd,
                master: pair.master,
                killer,
                wait: Some(wait),
                cols,
                rows,
                screen: None,
                kept: Kept::default(),
            },
            callbacks,
        )
    }

    /// Take over a terminal an earlier wheeld froze ([`Term::freeze`]) before it re-executed
    /// this one: its PTY master is still open as `frozen.fd`, and its shell, still this process's
    /// child, goes on writing to it. A screen that does not decode starts blank rather than ending
    /// the shell and the job it runs. Blocking: call from a blocking context.
    pub(crate) fn adopt(frozen: Frozen, callbacks: (OnTitle, OnStatus)) -> Result<Arc<Term>> {
        anyhow::ensure!(
            unsafe { libc::isatty(frozen.fd) } == 1,
            "fd {} is not a terminal",
            frozen.fd
        );
        // SAFETY: the handoff names fds the exec kept open for this process, each once.
        let fd = unsafe { OwnedFd::from_raw_fd(frozen.fd) };
        cloexec(fd.as_raw_fd(), true).context("mark the adopted PTY close-on-exec")?;
        let screen = match base64::engine::general_purpose::STANDARD.decode(&frozen.screen) {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                tracing::warn!(term = %frozen.id, error = %e, "the carried screen is not base64; the terminal starts blank");
                None
            }
        };
        let pid = frozen.pid;
        let wait: Option<Wait> = match (frozen.exited, pid) {
            (Some(_), _) | (None, None) => None,
            (None, Some(pid)) => Some(Box::new(move || wait_end(pid))),
        };
        let (cols, rows) = (frozen.cols.max(1), frozen.rows.max(1));
        let started = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(frozen.age_ms))
            .unwrap_or_else(std::time::Instant::now);
        Term::start(
            Start {
                id: frozen.id,
                pid,
                cwd: frozen.cwd,
                master: Box::new(AdoptedMaster { fd }),
                killer: Box::new(PidKiller(pid)),
                wait,
                cols,
                rows,
                screen,
                kept: Kept {
                    title: frozen.title,
                    exited: frozen.exited,
                    job_seen: frozen.job_seen,
                    records: frozen.records,
                    draft: match frozen.draft {
                        Some(false) => Default::default(),
                        _ => crate::draft::Draft::unknown(),
                    },
                    started: Some(started),
                },
            },
            callbacks,
        )
    }

    /// The threads every terminal runs: one writes input to the PTY, one owns the screen, and,
    /// while the shell runs, one reads its output.
    fn start(start: Start, (on_title, on_status): (OnTitle, OnStatus)) -> Result<Arc<Term>> {
        let Start { id, pid, cwd, master, killer, wait, cols, rows, screen: carried, kept } = start;
        let mut reader = master.try_clone_reader().context("clone pty reader")?;
        let mut writer = master.take_writer().context("take pty writer")?;
        let (input, input_rx) = std_mpsc::channel::<Vec<u8>>();
        let (screen, screen_rx) = std_mpsc::channel::<ScreenMsg>();
        let backlog = Backlog::new();
        let term = Arc::new(Term {
            id,
            pid,
            cwd,
            master: Mutex::new(master),
            killer: Mutex::new(killer),
            input,
            screen,
            exited: AtomicBool::new(kept.exited.is_some()),
            end: Mutex::new(kept.exited.map(|code| TermEnd { how: TermEndHow::Exited, code, signal: None })),
            adopted: kept.started.is_some(),
            started: kept.started.unwrap_or_else(std::time::Instant::now),
            job_seen: AtomicBool::new(kept.job_seen),
            title: Mutex::new(kept.title.clone()),
            status: Mutex::new(kept.records),
            typing: Mutex::new(Typing { draft: kept.draft, ..Typing::default() }),
            draft_gone: tokio::sync::Notify::new(),
            on_status,
            reader: ReaderStop::default(),
        });
        // Kept on the terminal before `on_title` hears it; weak, since the screen thread outlives
        // no terminal.
        let on_title: OnTitle = Box::new({
            let term = Arc::downgrade(&term);
            move |title| {
                if let Some(term) = term.upgrade() {
                    *term.title.lock().unwrap() = title.clone();
                }
                on_title(title);
            }
        });

        // Writes block when the shell stops reading, so they get their own thread.
        let wid = term.id.clone();
        std::thread::Builder::new()
            .name(format!("pty-w-{wid}"))
            .spawn(move || {
                for bytes in input_rx {
                    if writer
                        .write_all(&bytes)
                        .and_then(|_| writer.flush())
                        .is_err()
                    {
                        tracing::warn!(term = %wid, "pty write failed; dropping input");
                        break;
                    }
                }
            })?;

        // libghostty's terminal stays on the thread that made it, so this thread owns the screen.
        let sid = term.id.clone();
        let (made, made_rx) = std_mpsc::channel();
        let screen_backlog = backlog.clone();
        let title = kept.title;
        std::thread::Builder::new()
            .name(format!("pty-s-{sid}"))
            .spawn(move || {
                run_screen(sid, (cols, rows, carried, title), screen_rx, screen_backlog, made, on_title)
            })?;
        made_rx
            .recv()
            .context("screen thread stopped")?
            .context("create screen")?;

        let Some(wait) = wait else {
            // A shell that ended before this wheeld took the terminal over: its exit is all that
            // is left to say.
            let _ = term.screen.send(ScreenMsg::Exited(kept.exited.flatten()));
            *term.reader.done.0.lock().unwrap() = true;
            return Ok(term);
        };
        let t = term.clone();
        let stop = term.reader.stop.clone();
        let eof = term.reader.eof.clone();
        let done = term.reader.done.clone();
        let handle = std::thread::Builder::new()
            .name(format!("pty-r-{}", t.id))
            .spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                // Read here rather than on the screen thread: this thread knows the foreground
                // process the moment the output arrives, and sees the bytes in order.
                let mut scanner = crate::program_status::Scanner::default();
                let mut events = Vec::new();
                let mut frozen = false;
                loop {
                    if stop.load(Ordering::SeqCst) {
                        frozen = true;
                        break;
                    }
                    match reader.read(&mut buf) {
                        // `freeze` interrupts the read; the loop's top reads why.
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Ok(0) | Err(_) => {
                            eof.store(true, Ordering::SeqCst);
                            break;
                        }
                        Ok(n) => {
                            backlog.reserve(n);
                            let _ = t.screen.send(ScreenMsg::Output(buf[..n].to_vec()));
                            // A program the shell started draws as it starts, so its output is
                            // the moment to see it, however briefly it runs.
                            if !t.job_seen() && t.foreground().is_some_and(|g| Some(g) != t.pid) {
                                t.saw_job();
                            }
                            scanner.feed(&buf[..n], &mut events);
                            if !events.is_empty() {
                                t.program_events(std::mem::take(&mut events));
                            }
                        }
                    }
                }
                // A frozen terminal's shell goes on under the next wheeld, which waits for it.
                if !frozen {
                    if let Some(pid) = t.pid {
                        child_end(pid, false);
                    }
                    // Reaped under the lock, so `crashed` finds either the child or its end.
                    let mut held = t.end.lock().unwrap();
                    let end = wait();
                    // A signal has no code; the stream says 1 for it, as a shell does.
                    let code = end.as_ref().map(|e| e.code.unwrap_or(1));
                    tracing::info!(term = %t.id, ?end, "pty exited");
                    if let Some(why) = end.as_ref().and_then(crash) {
                        tracing::warn!(term = %t.id, %why, "terminal crashed");
                        t.notice(&format!("\r\nwheel: {why}\r\n"));
                    }
                    *held = end;
                    drop(held);
                    t.exited.store(true, Ordering::SeqCst);
                    t.program_events(vec![crate::program_status::Event::Exited]);
                    // The pane's record of how its process ended is written on a status refresh,
                    // which a program-status change alone would not ask for.
                    (t.on_status)();
                    let _ = t.screen.send(ScreenMsg::Exited(code));
                }
                let (lock, cvar) = &*done;
                *lock.lock().unwrap() = true;
                cvar.notify_all();
            })?;
        *term.reader.thread.lock().unwrap() = Some(handle);
        Ok(term)
    }

    /// Stop this terminal for a re-exec and say everything the next wheeld needs to carry it on:
    /// the reader stops between two reads, so every byte it took from the PTY is on the screen
    /// and the rest waits in the kernel, and the screen is encoded. After this the terminal reads
    /// nothing more in this process. Input queued for the shell and not yet written is lost.
    /// Blocking.
    pub(crate) fn freeze(&self) -> Result<Frozen> {
        self.stop_reader()?;
        let (reply, rx) = std_mpsc::channel();
        self.screen
            .send(ScreenMsg::Freeze(reply))
            .map_err(|_| anyhow::anyhow!("terminal {}'s screen thread is gone", self.id))?;
        let (screen, exited) = rx
            .recv()
            .map_err(|_| anyhow::anyhow!("terminal {}'s screen thread is gone", self.id))?;
        let screen = screen.map_err(|e| anyhow::anyhow!("encode the screen: {e:?}"))?;
        // A message half in is in doubt too.
        let draft = {
            let typing = self.typing.lock().unwrap();
            typing.behind.is_some() || typing.draft.held()
        };
        let master = self.master.lock().unwrap();
        let fd = master
            .as_raw_fd()
            .ok_or_else(|| anyhow::anyhow!("terminal {} has no PTY fd", self.id))?;
        let size = master.get_size().ok();
        Ok(Frozen {
            id: self.id.clone(),
            fd,
            pid: self.pid,
            cwd: self.cwd.clone(),
            cols: size.map_or(0, |s| s.cols),
            rows: size.map_or(0, |s| s.rows),
            title: self.title(),
            exited,
            job_seen: self.job_seen(),
            age_ms: u64::try_from(self.age().as_millis()).unwrap_or(u64::MAX),
            records: std::mem::take(&mut *self.status.lock().unwrap()),
            draft: Some(draft),
            screen: base64::engine::general_purpose::STANDARD.encode(&screen),
        })
    }

    /// Stop the reader thread between two reads: it is woken out of a blocking read with a
    /// signal, repeated until it says it stopped, since one sent before it enters the read is
    /// lost. poll(2) is no way to wait here: on macOS it "does not support devices". A reader
    /// that already read the PTY's end and waits for a shell that has not exited yet is left to
    /// wait: it reads nothing more, and the next wheeld waits for that shell in turn.
    fn stop_reader(&self) -> Result<()> {
        install_wake_handler();
        self.reader.stop.store(true, Ordering::SeqCst);
        let mut thread = self.reader.thread.lock().unwrap();
        let (lock, cvar) = &*self.reader.done;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut done = lock.lock().unwrap();
        while !*done {
            if self.reader.eof.load(Ordering::SeqCst) {
                return Ok(());
            }
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "terminal {}'s reader did not stop within 2 s",
                self.id
            );
            if let Some(thread) = thread.as_ref() {
                // The handle is not joined yet, so the thread id is still that thread's.
                unsafe { libc::pthread_kill(thread.as_pthread_t(), WAKE_SIGNAL) };
            }
            done = cvar.wait_timeout(done, std::time::Duration::from_millis(20)).unwrap().0;
        }
        drop(done);
        if let Some(thread) = thread.take() {
            let _ = thread.join();
        }
        Ok(())
    }

    /// The screen as it is now, then everything after. None if the screen thread is gone.
    /// `whole_lines` writes each soft-wrapped line whole, for a reader matching text.
    pub async fn attach(&self, whole_lines: bool) -> Option<Attachment> {
        self.resume(whole_lines, None).await
    }

    /// As [`Self::attach`], but when `from` is a position this screen still holds output after,
    /// the replay is only that output (`resumed`).
    pub async fn resume(&self, whole_lines: bool, from: Option<Position>) -> Option<Attachment> {
        let (reply, rx) = oneshot::channel();
        self.screen.send(ScreenMsg::Attach(reply, whole_lines, from)).ok()?;
        rx.await.ok()
    }

    /// What `wheel term read --until` does: the screen as it is now, then live
    /// output until `until` appears (output already on the screen counts), the shell exits, or
    /// `timeout` passes. With no `until`, it reads until the shell exits or the time runs out.
    /// Returns everything read, and how it ended.
    pub async fn read_text(
        &self,
        until: Option<&str>,
        timeout: std::time::Duration,
    ) -> (Vec<u8>, ReadEnd) {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut finder = until.map(wheel_proto::TextFinder::new);
        let Some(mut attached) = self.attach(true).await else {
            return (Vec::new(), ReadEnd::Exited(None));
        };
        let mut read = std::mem::take(&mut attached.replay);
        if finder.as_mut().is_some_and(|f| f.feed(&read)) {
            return (read, ReadEnd::Matched);
        }
        if let Some(code) = attached.exited {
            return (read, ReadEnd::Exited(code));
        }
        loop {
            match tokio::time::timeout_at(deadline, attached.rx.recv()).await {
                Err(_) => return (read, ReadEnd::TimedOut),
                Ok(Ok(TermEvent::Output(bytes))) => {
                    read.extend_from_slice(&bytes);
                    if finder.as_mut().is_some_and(|f| f.feed(&bytes)) {
                        return (read, ReadEnd::Matched);
                    }
                }
                Ok(Ok(TermEvent::Exited(code))) => return (read, ReadEnd::Exited(code)),
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return (read, ReadEnd::Exited(None))
                }
                // Output was dropped for this reader: start over from the screen as it is now.
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                    let Some(again) = self.attach(true).await else {
                        return (read, ReadEnd::Exited(None));
                    };
                    read = again.replay.clone();
                    attached = again;
                    attached.replay.clear();
                    if let Some(f) = finder.as_mut() {
                        f.clear();
                        if f.feed(&read) {
                            return (read, ReadEnd::Matched);
                        }
                    }
                    if let Some(code) = attached.exited {
                        return (read, ReadEnd::Exited(code));
                    }
                }
            }
        }
    }

    /// Queue input for the shell. Never blocks.
    pub fn write(&self, bytes: Vec<u8>) -> Result<()> {
        self.input
            .send(bytes)
            .map_err(|_| anyhow::anyhow!("terminal {} no longer accepts input", self.id))
    }

    /// Keep `bytes` for after the message being pasted, when one is and they hold a key.
    pub(crate) fn typed_behind(&self, bytes: &[u8]) -> bool {
        self.typing.lock().unwrap().keep(bytes)
    }

    /// Input a client sent, which the person may have typed. `kept`: it comes from
    /// [`Term::typed_since`].
    pub(crate) fn write_typed(&self, bytes: Vec<u8>, doing: crate::draft::Doing, kept: bool) -> Result<()> {
        let scene = crate::draft::Scene {
            doing,
            cols: self.info().cols,
            codex: &|| self.foreground().and_then(crate::resume::harness_of) == Some(crate::resume::Harness::Codex),
            // An agent can be the terminal's own process, with no shell under it.
            shell: &|| self.at_prompt() && self.pid.and_then(crate::resume::harness_of).is_none(),
        };
        // Written under the lock, so a held send that finds no draft pastes before the next key.
        let mut typing = self.typing.lock().unwrap();
        if !kept && typing.keep(&bytes) {
            return Ok(());
        }
        typing.draft.take(&bytes, std::time::Instant::now(), &scene);
        let sent = self.write(bytes);
        self.tell_draft(typing);
        sent
    }

    fn tell_draft(&self, typing: std::sync::MutexGuard<Typing>) {
        let held = typing.draft.held();
        drop(typing);
        if !held {
            self.draft_gone.notify_waiters();
        }
    }

    /// The agent's hooks reported a turn's start, `first` when they had reported nothing yet.
    pub(crate) fn turn_started(&self, first: bool) {
        // After a wheeld restart the first report can come from the middle of a turn.
        if first && self.adopted {
            return;
        }
        let mut typing = self.typing.lock().unwrap();
        typing.draft.turn_started(std::time::Instant::now());
        self.tell_draft(typing);
    }

    pub(crate) fn prompted(&self) {
        self.typing.lock().unwrap().draft.prompted();
    }

    /// Paste a message, and keep what the person types from here on for [`Term::typed_since`].
    /// Ok(false), with nothing written, when they have a draft and `hold` is set.
    pub(crate) fn paste_message(&self, paste: Vec<u8>, hold: bool) -> Result<bool> {
        let mut typing = self.typing.lock().unwrap();
        if hold && typing.draft.held() {
            return Ok(false);
        }
        self.write(paste)?;
        typing.behind = Some(Default::default());
        typing.pasted = true;
        Ok(true)
    }

    /// Submit the pasted message.
    pub(crate) fn submit_message(&self, key: Vec<u8>) -> Result<()> {
        let mut typing = self.typing.lock().unwrap();
        typing.draft.submitted();
        typing.pasted = false;
        self.write(key)
    }

    /// The next of what the person typed while a message went in; None once there is no more, and
    /// their keys go straight in again.
    pub(crate) fn typed_since(&self) -> Option<Vec<u8>> {
        let mut typing = self.typing.lock().unwrap();
        if std::mem::take(&mut typing.pasted) {
            typing.draft = crate::draft::Draft::unknown();
        }
        let next = typing.behind.as_mut().and_then(|b| b.pop_front());
        if next.is_none() {
            typing.behind = None;
        }
        next
    }

    /// Type `line` into the shell and press Return, as a person typing it at the prompt: the shell
    /// reads it once its startup files have run, and stays open after the line's program exits.
    pub fn type_line(&self, line: &str) -> Result<()> {
        self.write(format!("{line}\n").into_bytes())
    }

    /// Write `text` on the terminal's screen as wheeld's own words; no program reads it.
    pub(crate) fn notice(&self, text: &str) {
        let _ = self.screen.send(ScreenMsg::Notice(text.as_bytes().to_vec()));
    }

    /// The pane status this terminal's programs reported for themselves, if any did.
    pub(crate) fn program_status(&self) -> Option<wheel_proto::PaneStatus> {
        self.status.lock().unwrap().status()
    }

    /// A client shows the pane: done and error records have been seen and go. Tells nobody; the
    /// caller is recomputing statuses.
    pub(crate) fn program_status_seen(&self) {
        let gone = self.status.lock().unwrap().seen();
        if gone > 0 {
            tracing::info!(term = %self.id, records = gone, cause = "seen", "program status cleared");
        }
    }

    /// Drop the records of programs that have ended: their process is gone, or the shell holds
    /// the terminal again and the record was not the shell's own. Wheel's shells mark no prompt
    /// (OSC 133 A), so this is how a program that exits without a last report stops showing
    /// working. A record the shell itself made (a shell function's report) stays until a prompt
    /// mark, a new report or the shell's exit, as does one made over ssh until ssh ends.
    pub(crate) fn end_ended_programs(&self) {
        let at_prompt = self.at_prompt();
        let changed = {
            let mut records = self.status.lock().unwrap();
            let before = records.status();
            let gone = records.end_programs(|owner| {
                owner.is_some_and(|pid| !crate::program_status::alive(pid) || (at_prompt && Some(pid) != self.pid))
            });
            if gone > 0 {
                tracing::info!(term = %self.id, records = gone, cause = "program ended", "program status cleared");
            }
            records.status() != before
        };
        if changed {
            (self.on_status)();
        }
    }

    /// Apply what the scanner found, in order, and tell `on_status` if the pane status changed.
    fn program_events(&self, events: Vec<crate::program_status::Event>) {
        use crate::program_status::{parse, Event, QUERY_REPLY};
        let owner = self.foreground();
        let changed = {
            let mut records = self.status.lock().unwrap();
            let before = records.status();
            for event in events {
                let (gone, cause) = match event {
                    Event::Report(body) => match parse(&body) {
                        Ok(report) => {
                            tracing::info!(
                                term = %self.id,
                                id = %report.id,
                                state = report.state_name(),
                                kind = ?report.kind,
                                progress = ?report.progress,
                                app = ?report.app,
                                msg_chars = ?report.msg.as_ref().map(|m| m.chars().count()),
                                ?owner,
                                "program status reported"
                            );
                            tracing::debug!(term = %self.id, msg = ?report.msg, title = ?report.title, "program status text");
                            (records.apply(report, owner), "clear")
                        }
                        Err(why) => {
                            tracing::info!(term = %self.id, %why, "program status report discarded");
                            (0, "")
                        }
                    },
                    Event::Query => {
                        tracing::debug!(term = %self.id, "program status query answered");
                        let _ = self.write(QUERY_REPLY.to_vec());
                        (0, "")
                    }
                    Event::Progress(state, progress) => {
                        let mapped = records.progress(state, progress, owner);
                        tracing::debug!(term = %self.id, state, ?progress, mapped, "terminal progress reported");
                        (0, "")
                    }
                    Event::PromptStart => (records.end_programs(|_| true), "prompt"),
                    Event::Exited => (records.end_programs(|_| true), "exit"),
                    Event::Reset => (records.reset(), "reset"),
                };
                if gone > 0 {
                    tracing::info!(term = %self.id, records = gone, cause, "program status cleared");
                }
            }
            let after = records.status();
            if after != before {
                // A progress bar changes the status every percent; only a change of kind is news.
                let kind = |s: &Option<wheel_proto::PaneStatus>| s.as_ref().map(std::mem::discriminant);
                if kind(&after) != kind(&before) {
                    tracing::info!(term = %self.id, old = ?before, new = ?after, "program status changed");
                } else {
                    tracing::debug!(term = %self.id, old = ?before, new = ?after, "program status changed");
                }
            }
            after != before
        };
        if changed {
            (self.on_status)();
        }
    }

    /// Whether the shell itself holds the terminal's foreground: it is at its prompt, or still
    /// running its startup files, with no program of its own running.
    pub fn at_prompt(&self) -> bool {
        self.pid.is_some() && self.foreground() == self.pid
    }

    /// Resize the daemon's screen, then the PTY. In that order, the redraw the shell sends for
    /// the new size reaches a screen that already has it.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let master = self.master.lock().unwrap();
        let _ = self.screen.send(ScreenMsg::Resize(cols, rows));
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        if let Err(e) = master.resize(size) {
            if let Ok(old) = master.get_size() {
                let _ = self.screen.send(ScreenMsg::Resize(old.cols, old.rows));
            }
            return Err(e);
        }
        Ok(())
    }

    /// Hang up the shell (SIGHUP). Its exit arrives as usual once it is gone.
    pub fn kill(self: &Arc<Self>) {
        if let Err(e) = self.killer.lock().unwrap().kill() {
            // ESRCH: the shell already exited.
            tracing::debug!(term = %self.id, error = %e, "kill");
            return;
        }
        let Some(pid) = self.pid else { return };
        let term = self.clone();
        let again = std::thread::Builder::new().name(format!("pty-k-{}", self.id)).spawn(move || {
            // bash at its prompt acts on a SIGHUP that came while it waits for a key. One that came
            // just before is only noted, and the shell sits there until a second one.
            std::thread::sleep(std::time::Duration::from_millis(500));
            // The shell is reaped under this lock, so its pid cannot name another process here.
            let end = term.end.lock().unwrap();
            if end.is_none() && !term.exited.load(Ordering::SeqCst) {
                unsafe { libc::kill(pid as libc::pid_t, libc::SIGHUP) };
            }
        });
        if let Err(e) = again {
            tracing::warn!(term = %self.id, error = %e, "no thread to hang the shell up again");
        }
    }

    /// How long ago this terminal started.
    pub fn age(&self) -> std::time::Duration {
        self.started.elapsed()
    }

    /// Record that a program other than the shell held this terminal's foreground.
    pub fn saw_job(&self) {
        self.job_seen.store(true, Ordering::SeqCst);
    }

    /// Whether a program other than the shell has held this terminal's foreground.
    pub fn job_seen(&self) -> bool {
        self.job_seen.load(Ordering::SeqCst)
    }

    /// The process group leader in the foreground of this terminal: the shell at its prompt, or
    /// the program the shell started and is waiting for.
    pub fn foreground(&self) -> Option<u32> {
        let leader = self.master.lock().unwrap().process_group_leader()?;
        u32::try_from(leader).ok().filter(|pid| *pid > 0)
    }

    /// Why the terminal's process has crashed, asking the kernel when the reader has not said yet:
    /// a start that is about to be reported asks this. None while it runs.
    pub(crate) fn crashed(&self) -> Option<String> {
        let end = self.end.lock().unwrap();
        match end.as_ref() {
            Some(end) => crash(end),
            None => child_end(self.pid?, true).as_ref().and_then(crash),
        }
    }

    /// How the process ended; None while it runs.
    pub fn end(&self) -> Option<TermEnd> {
        self.end.lock().unwrap().clone()
    }

    pub fn info(&self) -> TermInfo {
        let size = self.master.lock().unwrap().get_size().ok();
        TermInfo {
            id: self.id.clone(),
            pid: self.pid,
            cwd: self.cwd.clone(),
            cols: size.map(|s| s.cols).unwrap_or(0),
            rows: size.map(|s| s.rows).unwrap_or(0),
            alive: !self.exited.load(Ordering::SeqCst),
        }
    }
}

/// Feed the shell's output through the daemon's copy of the screen and on to every client, until
/// the terminal and its reader are both gone. `made` reports whether the screen could be created.
/// `start` is the size, the screen an earlier wheeld drew, encoded (None for a new one), and the
/// title it last had. A carried screen that does not decode is replaced by a blank one.
fn run_screen(
    id: String,
    (cols, rows, carried, mut title): (u16, u16, Option<Vec<u8>>, Option<String>),
    rx: std_mpsc::Receiver<ScreenMsg>,
    backlog: Arc<Backlog>,
    made: std_mpsc::Sender<Result<()>>,
    on_title: OnTitle,
) {
    let decoded = carried.map(|bytes| decode_screen(&bytes)).and_then(|decoded| {
        decoded
            .inspect(|_| tracing::info!(term = %id, "carried screen decoded"))
            .inspect_err(|e| tracing::warn!(term = %id, error = %e, "the carried screen does not decode; the terminal starts blank"))
            .ok()
    });
    let made_screen = match decoded {
        Some(screen) => Ok(screen),
        None => new_screen(cols, rows),
    };
    let mut screen = match made_screen {
        Ok(screen) => screen,
        Err(e) => {
            let _ = made.send(Err(anyhow::anyhow!("{e:?}")));
            return;
        }
    };
    let _ = made.send(Ok(()));
    let _close = CloseBacklog(backlog.clone());
    let (tx, _) = broadcast::channel(1024);
    let mut recent = Recent::new();
    let mut exited = None;
    for msg in rx {
        match msg {
            ScreenMsg::Output(bytes) => {
                let n = bytes.len();
                screen.vt_write(&bytes);
                // Replies to the shell's queries come from the attached clients, not from here.
                let set = screen
                    .events()
                    .filter_map(|event| match event {
                        ghostty_vt::Event::TitleChanged(raw) => Some(clean_title(&raw)),
                        _ => None,
                    })
                    .next_back();
                if let Some(set) = set.filter(|set| *set != title) {
                    title = set.clone();
                    on_title(set);
                }
                let bytes: Arc<[u8]> = Arc::from(bytes);
                recent.push(bytes.clone());
                let _ = tx.send(TermEvent::Output(bytes));
                backlog.release(n);
            }
            ScreenMsg::Notice(bytes) => {
                screen.vt_write(&bytes);
                let bytes: Arc<[u8]> = Arc::from(bytes);
                recent.push(bytes.clone());
                let _ = tx.send(TermEvent::Output(bytes));
            }
            ScreenMsg::Resize(cols, rows) => {
                if let Err(e) = screen.resize(cols, rows, 0, 0) {
                    tracing::warn!(term = %id, cols, rows, error = ?e, "screen resize failed");
                }
            }
            ScreenMsg::Exited(code) => {
                exited = Some(code);
                let _ = tx.send(TermEvent::Exited(code));
            }
            ScreenMsg::Attach(reply, whole_lines, from) => {
                let since = from.and_then(|from| recent.since(from));
                let resumed = since.is_some();
                let replay = since.unwrap_or_else(|| replay(&id, &screen, whole_lines));
                let _ = reply.send(Attachment {
                    replay,
                    resumed,
                    at: recent.at(),
                    exited,
                    rx: tx.subscribe(),
                });
            }
            ScreenMsg::Freeze(reply) => {
                let encoded = ghostty_vt::snapshot::encode(&screen).map(|b| b.to_vec());
                let _ = reply.send((encoded, exited));
            }
        }
    }
}

/// Wakes a reader still waiting for room when the screen thread ends, however it ends.
struct CloseBacklog(Arc<Backlog>);

impl Drop for CloseBacklog {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// A title as a pane shows it: one line, without the spinner or status glyphs a program puts in
/// front (Claude Code's `✳` and braille frames), so a spinner turning is no change. None when
/// nothing is left.
pub(crate) fn clean_title(raw: &str) -> Option<String> {
    let text = raw.trim_start_matches(|c: char| c.is_whitespace() || (!c.is_ascii() && !c.is_alphanumeric()));
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().take(wheel_proto::PANE_NAME_CHARS).collect();
    (!text.is_empty()).then_some(text)
}

/// The daemon's copy of a screen: `SCROLLBACK_LINES` of history, and the unfinished tail of the
/// output kept so an attach can carry it.
fn new_screen(cols: u16, rows: u16) -> ghostty_vt::error::Result<Terminal> {
    let mut screen = Terminal::new(Options {
        cols,
        rows,
        ..Options::default()
    })?;
    screen
        .set_scrollback_max_lines(Some(SCROLLBACK_LINES))?
        .set_continuation_max_bytes(CONTINUATION_CAP)?;
    Ok(screen)
}

/// What an attaching client is sent: the screen as it is now (with the shell screen behind it
/// when a full-screen app holds the alternate screen), then the escape sequence or character the
/// last output left unfinished, so the live output that finishes it lands in the same place as on
/// the daemon's screen.
///
/// A terminal gets each row as wheeld's screen holds it, so the cursor lands on its row whatever
/// size the terminal has when the replay arrives. `whole_lines` instead writes a soft-wrapped line
/// as one line, so a reader matching text finds it across the wrap.
fn replay(id: &str, screen: &Terminal, whole_lines: bool) -> Vec<u8> {
    let drawn = if matches!(screen.active_screen(), Ok(Screen::Alternate)) {
        both_screens(id, screen, whole_lines).or_else(|e| {
            tracing::warn!(
                term = %id,
                error = ?e,
                "shell screen snapshot failed; attaching the alternate screen alone"
            );
            snapshot(screen, whole_lines)
        })
    } else {
        snapshot(screen, whole_lines)
    };
    let mut replay = match drawn {
        Ok(replay) => replay,
        Err(e) => {
            tracing::warn!(term = %id, error = ?e, "screen snapshot failed; attaching blank");
            return Vec::new();
        }
    };
    // Past CONTINUATION_CAP the sequence is dropped from the replay (an OSC 52 clipboard write or
    // a Kitty image can run to megabytes).
    if let Ok(unfinished) = screen.continuation() {
        replay.extend_from_slice(&unfinished);
    }
    replay
}

/// VT output that draws `screen` on a reset terminal: its history and cells with their styles,
/// the modes that differ from the defaults (the alternate screen, cursor keys, mouse reporting,
/// bracketed paste), the scrolling region, the tab stops, and the cursor and pen last; the color
/// palette only when a program changed it, and the default foreground, background and cursor
/// colors only when they differ from the terminal's own.
fn snapshot(screen: &Terminal, whole_lines: bool) -> ghostty_vt::error::Result<Vec<u8>> {
    let palette_changed = screen.color_palette()?.0 != screen.default_color_palette()?.0;
    let options = screen_options(whole_lines)
        .with_modes(true)
        .with_scrolling_region(true)
        .with_tabstops(true)
        .with_palette(palette_changed)
        .with_keyboard(true)
        .with_pwd(true);
    let mut out = Formatter::new(screen, options)?.format_alloc()?.to_vec();
    for (code, now, default) in [
        (10, screen.fg_color()?, screen.default_fg_color()?),
        (11, screen.bg_color()?, screen.default_bg_color()?),
        (12, screen.cursor_color()?, screen.default_cursor_color()?),
    ] {
        if let (Some(c), true) = (now, now != default) {
            out.extend_from_slice(
                format!("\x1b]{code};rgb:{:02x}/{:02x}/{:02x}\x1b\\", c.r, c.g, c.b).as_bytes(),
            );
        }
    }
    Ok(out)
}

/// What one screen carries besides its cells: the cursor, pen, hyperlink, protection, Kitty
/// keyboard flags and character sets; with `whole_lines`, each soft-wrapped line as one line.
fn screen_options<'t, 's>(whole_lines: bool) -> FormatterOptions<'t, 's> {
    FormatterOptions::new()
        .with_format(Format::Vt)
        .with_unwrap(whole_lines)
        .with_cursor(true)
        .with_style(true)
        .with_hyperlink(true)
        .with_protection(true)
        .with_kitty_keyboard(true)
        .with_charsets(true)
}

/// VT output that draws `screen`, which a full-screen app holds on the alternate screen, on a
/// reset terminal: the primary screen's history and cells with the cursor and pen the app's exit
/// returns to, the switch to the alternate screen, then [`snapshot`] of the alternate screen.
///
/// The formatter reads only the active screen and writes the alternate-screen mode ahead of the
/// cells, and every mode that switches screens moves the cursor or erases the alternate screen, so
/// both screens are drawn from a copy of the daemon's screen.
fn both_screens(id: &str, screen: &Terminal, whole_lines: bool) -> ghostty_vt::error::Result<Vec<u8>> {
    let encoded = ghostty_vt::snapshot::encode(screen)?;
    let mut copy = ghostty_vt::snapshot::Decoder::from_slice(&encoded).decode()?;
    let mut enter = Vec::new();
    for mode in [
        Mode::ALT_SCREEN_LEGACY,
        Mode::ALT_SCREEN,
        Mode::ALT_SCREEN_SAVE,
    ] {
        if copy.mode(mode)? {
            enter.extend_from_slice(format!("\x1b[?{}h", mode.value()).as_bytes());
            // Only the flag: the copy stays on the alternate screen.
            copy.set_mode(mode, false)?;
        }
    }
    let alternate = snapshot(&copy, whole_lines)?;
    // CAN ends whatever sequence the copy's parser was in; leaving 1049 restores the cursor the
    // app's entry saved, the one the client's own `ESC[?1049h` saves in turn.
    copy.vt_write(b"\x18\x1b[?1049l");
    let mut replay = Formatter::new(&copy, screen_options(whole_lines))?
        .format_alloc()?
        .to_vec();
    tracing::info!(
        term = %id,
        primary_bytes = replay.len(),
        alternate_bytes = alternate.len(),
        "attach draws the shell screen behind the alternate screen"
    );
    replay.extend_from_slice(&enter);
    // The alternate screen's cells are drawn from the top left with the default pen, not from
    // the shell's cursor with the shell's pen; the switch saved both for the app's exit.
    replay.extend_from_slice(b"\x1b[H\x1b[0m");
    replay.extend_from_slice(&alternate);
    Ok(replay)
}

/// The longest unfinished sequence the daemon's screen keeps for an attach.
const CONTINUATION_CAP: usize = 1 << 20;

/// A screen [`Term::freeze`] encoded, with the history and continuation limits a new screen
/// gets, which the snapshot does not carry.
fn decode_screen(bytes: &[u8]) -> Result<Terminal> {
    let mut decoder = ghostty_vt::snapshot::Decoder::from_slice(bytes);
    // So an attach still carries a sequence the shell left unfinished when the screen froze.
    decoder
        .set_retain_continuation(true)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut screen = decoder
        .decode()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    screen
        .set_scrollback_max_lines(Some(SCROLLBACK_LINES))
        .and_then(|s| s.set_continuation_max_bytes(CONTINUATION_CAP))
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(screen)
}

/// The signal [`Term::freeze`] wakes a reader thread out of its read with.
const WAKE_SIGNAL: libc::c_int = libc::SIGUSR2;

/// A handler that does nothing, installed without `SA_RESTART`, so the signal ends a blocking
/// read with EINTR instead of ending the process.
fn install_wake_handler() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    extern "C" fn wake(_: libc::c_int) {}
    ONCE.call_once(|| unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = wake as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        action.sa_flags = libc::SA_ONSTACK;
        libc::sigaction(WAKE_SIGNAL, &action, std::ptr::null_mut());
    });
}

/// Set or clear close-on-exec on `fd`.
pub(crate) fn cloexec(fd: RawFd, on: bool) -> std::io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let flags = if on { flags | libc::FD_CLOEXEC } else { flags & !libc::FD_CLOEXEC };
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Wait for child `pid` and say how it ended: the exit code, or 1 for a signal.
pub(crate) fn wait_pid(pid: u32) -> Option<u32> {
    wait_end(pid).map(|end| end.code.unwrap_or(1))
}

/// Wait for child `pid` and say how it ended.
fn wait_end(pid: u32) -> Option<TermEnd> {
    use std::os::unix::process::ExitStatusExt;
    let mut status = 0;
    loop {
        let rc = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) };
        if rc == pid as libc::pid_t {
            let status = std::process::ExitStatus::from_raw(status);
            return Some(match status.signal() {
                Some(signal) => TermEnd { how: TermEndHow::Signaled, code: None, signal: Some(signal_name(signal)) },
                None => TermEnd { how: TermEndHow::Exited, code: status.code().map(|c| c as u32), signal: None },
            });
        }
        if rc < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return None;
    }
}

/// How child `pid` ended, leaving it to be reaped. With `now`, None while it still runs.
fn child_end(pid: u32, now: bool) -> Option<TermEnd> {
    let options = libc::WEXITED | libc::WNOWAIT | if now { libc::WNOHANG } else { 0 };
    loop {
        // SAFETY: all zeroes is a `siginfo_t`, and `waitid` writes only into it.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        if unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) } == 0 {
            // SAFETY: `waitid` filled the fields of a child's end, or left them zero.
            let (of, status) = unsafe { (info.si_pid(), info.si_status()) };
            return (of != 0).then(|| match info.si_code {
                libc::CLD_EXITED => TermEnd { how: TermEndHow::Exited, code: Some(status as u32), signal: None },
                _ => TermEnd { how: TermEndHow::Signaled, code: None, signal: Some(signal_name(status)) },
            });
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return None;
        }
    }
}

/// What to say of a terminal whose process ended `end` by crashing: a signal neither a program
/// leaving by itself nor a person stopping it sends. None for any other end. It does not say
/// whether the program ran: a death at its exec and one an hour later look the same.
fn crash(end: &TermEnd) -> Option<String> {
    let crashes = [libc::SIGILL, libc::SIGBUS, libc::SIGSEGV, libc::SIGABRT, libc::SIGTRAP, libc::SIGFPE, libc::SIGSYS];
    let signal = end.signal.as_ref().filter(|signal| crashes.iter().any(|&c| signal_name(c) == **signal))?;
    Some(format!("this terminal's program crashed ({signal})"))
}

/// The person's login shell: `$SHELL` when it can be run, else the account's, named with a
/// leading dash so it reads its login files. `given` is a `SHELL` the launch sets.
fn login_shell(given: Option<&str>) -> Spawn {
    let runs = |shell: &std::ffi::OsStr| {
        std::ffi::CString::new(shell.as_encoded_bytes())
            // SAFETY: a NUL-terminated string that outlives the call.
            .is_ok_and(|s| unsafe { libc::access(s.as_ptr(), libc::X_OK) } == 0)
    };
    let shell = given
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("SHELL"))
        .filter(|s| runs(s))
        .unwrap_or_else(account_shell);
    let name = Path::new(&shell).file_name().unwrap_or(&shell).to_string_lossy().into_owned();
    let mut cmd = Spawn::new(&shell);
    cmd.arg0(format!("-{name}"));
    if cmd.get_env("SHELL").is_none() {
        cmd.env("SHELL", &shell);
    }
    cmd
}

/// The shell the password database gives this account, else `/bin/sh`.
fn account_shell() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt as _;
    // SAFETY: the entry getpwuid returns is read before any other call that could overwrite it.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() || (*entry).pw_shell.is_null() {
            return "/bin/sh".into();
        }
        std::ffi::OsString::from_vec(std::ffi::CStr::from_ptr((*entry).pw_shell).to_bytes().to_vec())
    }
}

/// A signal's name (`strsignal`).
fn signal_name(signal: i32) -> String {
    // SAFETY: strsignal returns a NUL-terminated string that is read before any other call.
    let name = unsafe { libc::strsignal(signal) };
    if name.is_null() {
        return format!("Signal {signal}");
    }
    unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy().into_owned()
}

/// The PTY master of a terminal an earlier wheeld started, taken over across its exec.
struct AdoptedMaster {
    fd: OwnedFd,
}

impl AdoptedMaster {
    fn dup(&self) -> Result<std::fs::File, anyhow::Error> {
        Ok(std::fs::File::from(self.fd.try_clone()?))
    }
}

impl MasterPty for AdoptedMaster {
    fn resize(&self, size: PtySize) -> Result<(), anyhow::Error> {
        let size = libc::winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: size.pixel_width,
            ws_ypixel: size.pixel_height,
        };
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::TIOCSWINSZ, &size as *const _) } != 0 {
            anyhow::bail!("resize the PTY: {}", std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn get_size(&self) -> Result<PtySize, anyhow::Error> {
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::TIOCGWINSZ, &mut size as *mut _) } != 0 {
            anyhow::bail!("read the PTY's size: {}", std::io::Error::last_os_error());
        }
        Ok(PtySize {
            rows: size.ws_row,
            cols: size.ws_col,
            pixel_width: size.ws_xpixel,
            pixel_height: size.ws_ypixel,
        })
    }

    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>, anyhow::Error> {
        Ok(Box::new(self.dup()?))
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>, anyhow::Error> {
        Ok(Box::new(self.dup()?))
    }

    fn process_group_leader(&self) -> Option<libc::pid_t> {
        let leader = unsafe { libc::tcgetpgrp(self.fd.as_raw_fd()) };
        (leader > 0).then_some(leader)
    }

    fn as_raw_fd(&self) -> Option<RawFd> {
        Some(self.fd.as_raw_fd())
    }

    fn tty_name(&self) -> Option<std::path::PathBuf> {
        None
    }
}

/// Hangs up a shell.
#[derive(Debug, Clone, Copy)]
struct PidKiller(Option<u32>);

impl ChildKiller for PidKiller {
    fn kill(&mut self) -> std::io::Result<()> {
        let Some(pid) = self.0 else { return Ok(()) };
        if unsafe { libc::kill(pid as libc::pid_t, libc::SIGHUP) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(*self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resume_gets_exactly_the_output_since_its_position_while_it_is_held() {
        let mut recent = Recent::new();
        let start = recent.at();
        recent.push(Arc::from(&b"hello "[..]));
        let mid = recent.at();
        recent.push(Arc::from(&b"world"[..]));
        assert_eq!(recent.since(start).as_deref(), Some(&b"hello world"[..]));
        assert_eq!(recent.since(Position { offset: 3, ..mid }).as_deref(), Some(&b"lo world"[..]));
        assert_eq!(recent.since(recent.at()).as_deref(), Some(&b""[..]));
        assert_eq!(recent.since(Position { offset: 12, ..mid }), None, "past the end");
        assert_eq!(recent.since(Position { epoch: mid.epoch ^ 1, ..mid }), None, "another screen");
        for _ in 0..3 {
            recent.push(Arc::from(vec![b'x'; RECENT_KEEP / 2]));
        }
        assert_eq!(recent.since(start), None, "dropped once more than RECENT_KEEP followed it");
        let kept = recent.at().offset - recent.start;
        assert!(kept as usize <= RECENT_KEEP, "{kept}");
    }

    #[test]
    fn a_title_drops_its_spinner_and_keeps_its_text() {
        assert_eq!(clean_title("✳ Pane naming").as_deref(), Some("Pane naming"));
        assert_eq!(clean_title("⠂ Pane naming").as_deref(), Some("Pane naming"));
        assert_eq!(clean_title("~/Projects/wheel").as_deref(), Some("~/Projects/wheel"));
        assert_eq!(clean_title("Ünïcode  first\nline").as_deref(), Some("Ünïcode first line"));
        assert_eq!(clean_title(" ✳ "), None);
        assert_eq!(clean_title(&"x".repeat(500)).map(|t| t.chars().count()), Some(wheel_proto::PANE_NAME_CHARS));
    }

    fn plain(t: &Terminal) -> String {
        let opts = FormatterOptions::new().with_format(Format::Plain);
        let text = Formatter::new(t, opts).unwrap().format_alloc().unwrap();
        String::from_utf8(text.to_vec()).unwrap()
    }

    fn styled(t: &Terminal) -> Vec<u8> {
        let opts = FormatterOptions::new()
            .with_format(Format::Vt)
            .with_style(true);
        Formatter::new(t, opts)
            .unwrap()
            .format_alloc()
            .unwrap()
            .to_vec()
    }

    /// Writes `first` to the daemon's screen, attaches a client, then writes `rest` to both, and
    /// returns them.
    fn attach_between(first: &[u8], rest: &[u8]) -> (Terminal, Terminal) {
        let mut daemon = new_screen(20, 3).unwrap();
        daemon.vt_write(first);
        let replay = replay("t", &daemon, false);
        daemon.vt_write(rest);
        let mut client = Terminal::new(Options {
            cols: 20,
            rows: 3,
            ..Options::default()
        })
        .unwrap();
        client.vt_write(&replay);
        client.vt_write(rest);
        (daemon, client)
    }

    /// The tab stops, palette and default colors a program set come back after a reattach.
    #[test]
    fn palette_default_colors_and_tab_stops_survive_an_attach() {
        // Clear every tab stop, set one at column 5, change palette entry 1, the default
        // foreground and background, then park the cursor on row 2 column 3.
        let program: &[u8] = b"\x1b[3g\x1b[1;6H\x1bH\x1b]4;1;rgb:12/34/56\x1b\\\
            \x1b]10;rgb:aa/bb/cc\x1b\\\x1b]11;rgb:01/02/03\x1b\\\x1b[2;4Hhi";
        let (mut daemon, mut client) = attach_between(program, b"");
        let cursor = |t: &Terminal| (t.cursor_x().unwrap(), t.cursor_y().unwrap());
        assert_eq!(cursor(&client), (5, 1));
        assert_eq!(cursor(&client), cursor(&daemon));
        let rgb = |c: Option<ghostty_vt::style::RgbColor>| c.map(|c| (c.r, c.g, c.b));
        assert_eq!(rgb(client.fg_color().unwrap()), Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(rgb(client.bg_color().unwrap()), Some((1, 2, 3)));
        let red = |t: &Terminal| t.color_palette().unwrap().0[1];
        assert_eq!(red(&client), red(&daemon));
        assert_eq!(
            (red(&client).r, red(&client).g, red(&client).b),
            (0x12, 0x34, 0x56)
        );
        // A tab from column 0 stops at the one stop set, column 5, not at column 8.
        for t in [&mut daemon, &mut client] {
            t.vt_write(b"\x1b[1;1H\tX");
        }
        assert_eq!(plain(&client), plain(&daemon));
        assert_eq!(cursor(&client), (6, 0));
    }

    /// An unchanged palette and default colors add nothing to the replay.
    #[test]
    fn a_default_palette_adds_no_color_sequences() {
        let screen = new_screen(20, 3).unwrap();
        let text = String::from_utf8_lossy(&snapshot(&screen, false).unwrap()).into_owned();
        assert!(
            !text.contains("\x1b]4;") && !text.contains("\x1b]10;"),
            "{text:?}"
        );
    }

    /// The daemon's screen and a client given the replay end the same, even when an attach falls
    /// between two reads that split a sequence.
    #[test]
    fn a_client_attaching_mid_sequence_draws_what_the_daemon_draws() {
        let (daemon, client) = attach_between(b"ab\x1b[3", b"1mred\x1b[0m");
        assert_eq!(plain(&client), "abred");
        assert_eq!(plain(&client), plain(&daemon));
    }

    /// A client that attached while an app held the alternate screen gets the shell's screen
    /// and history back, and its cursor, when the app exits.
    #[test]
    fn the_shell_screen_returns_when_an_app_attached_on_the_alternate_screen_exits() {
        // The shell's pen is red when the app starts, and the app draws with the default pen.
        let shell: &[u8] = b"one\r\ntwo\r\nthree\r\nfour\r\n$ vim\x1b[31m";
        let app: &[u8] = b"\x1b[?1049h\x1b[0m\x1b[H~ vim text\x1b[3";
        let (mut daemon, mut client) = attach_between(&[shell, app].concat(), b"1mX\x1b[0m");
        assert_eq!(plain(&client), "~ vim textX");
        assert_eq!(plain(&client), plain(&daemon));
        assert_eq!(styled(&client), styled(&daemon));

        let exit: &[u8] = b"\x1b[?1049l";
        daemon.vt_write(exit);
        client.vt_write(exit);
        assert_eq!(plain(&client), "one\ntwo\nthree\nfour\n$ vim");
        assert_eq!(plain(&client), plain(&daemon));
        let cursor = |t: &Terminal| (t.cursor_x().unwrap(), t.cursor_y().unwrap());
        assert_eq!(cursor(&client), cursor(&daemon));
    }

    #[test]
    fn only_a_crash_signal_is_a_crash() {
        let signaled = |signal| TermEnd { how: TermEndHow::Signaled, code: None, signal: Some(signal_name(signal)) };
        let why = crash(&signaled(libc::SIGILL)).unwrap();
        assert!(why.contains(&signal_name(libc::SIGILL)), "{why}");
        for stopped in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM, libc::SIGKILL] {
            assert_eq!(crash(&signaled(stopped)), None);
        }
        assert_eq!(crash(&TermEnd { how: TermEndHow::Exited, code: Some(1), signal: None }), None);
    }

    fn callbacks() -> (OnTitle, OnStatus) {
        (Box::new(|_| {}), Box::new(|| {}))
    }

    /// Stands in for `wheeld-tty`, which a unit test has no binary of: `/bin/sh` is
    /// bash on macOS, which takes a terminal it holds as its controlling one.
    fn tty_helper() -> (crate::test_support::Scratch, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::test_support::scratch();
        let path = dir.join("wheeld-tty");
        std::fs::write(&path, "#!/bin/sh\nprogram=$1\nshift 2\nprintf . >&3\nexec 3>&-\nexec \"$program\" \"$@\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, path)
    }

    /// A terminal frozen while its shell prints, then adopted from the same PTY, has every line
    /// the shell printed, in order, and its shell still answers: the freeze loses no byte. The
    /// test stands in for the exec: the old terminal is leaked, as an exec leaves it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_frozen_terminal_carries_on_when_adopted() {
        let mut cmd = Spawn::new("/bin/sh");
        cmd.env("PS1", "$ ");
        let (_dir, helper) = tty_helper();
        let term = tokio::task::spawn_blocking(move || {
            Term::spawn_with("t1".into(), "/".into(), cmd, (80, 24), callbacks(), &helper)
        })
        .await
        .unwrap()
        .unwrap();
        let pid = term.pid;
        term.type_line("i=0; while [ $i -lt 3000 ]; do echo line-$i; i=$((i+1)); done; echo end-$((40+2))")
            .unwrap();
        // Frozen mid-output: the loop is still printing.
        let (_, end) = term.read_text(Some("line-200"), crate::test_support::HANG).await;
        assert_eq!(end, ReadEnd::Matched);
        let frozen = {
            let term = term.clone();
            tokio::task::spawn_blocking(move || term.freeze()).await.unwrap().unwrap()
        };
        assert_eq!(frozen.pid, pid);
        assert_eq!(frozen.exited, None);
        std::mem::forget(term);
        let adopted = tokio::task::spawn_blocking(move || Term::adopt(frozen, callbacks()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(adopted.pid, pid);
        let (read, end) = adopted.read_text(Some("end-42"), crate::test_support::HANG).await;
        assert_eq!(end, ReadEnd::Matched, "{}", String::from_utf8_lossy(&read));
        let text = String::from_utf8_lossy(&adopted.attach(true).await.unwrap().replay).into_owned();
        let numbers: Vec<u32> = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("line-")?.parse().ok())
            .collect();
        assert_eq!(numbers, (0..3000).collect::<Vec<_>>(), "every line once, in order");
        adopted.type_line("echo again-$((6*7))").unwrap();
        let (_, end) = adopted.read_text(Some("again-42"), crate::test_support::HANG).await;
        assert_eq!(end, ReadEnd::Matched);
        adopted.kill();
    }

    /// A shell that only notes the first hang-up, as bash can, still ends.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_shell_that_only_notes_its_hang_up_still_ends() {
        let mut cmd = Spawn::new("/bin/sh");
        cmd.args(["-c", "trap 'n=$((n+1)); [ $n -lt 2 ] || exit 3' HUP; sleep 30 </dev/null >/dev/null 2>&1 & echo ready-$((40+2)); while :; do wait; done"]);
        let (_dir, helper) = tty_helper();
        let term = tokio::task::spawn_blocking(move || {
            Term::spawn_with("t3".into(), "/".into(), cmd, (80, 24), callbacks(), &helper)
        })
        .await
        .unwrap()
        .unwrap();
        let (_, end) = term.read_text(Some("ready-42"), crate::test_support::HANG).await;
        assert_eq!(end, ReadEnd::Matched);
        term.kill();
        let (_, end) = term.read_text(None, std::time::Duration::from_secs(5)).await;
        assert_eq!(end, ReadEnd::Exited(Some(3)));
    }

    /// A terminal whose shell exited before the freeze comes back exited, with its status and
    /// its screen.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_exited_terminal_is_carried_as_exited() {
        let mut cmd = Spawn::new("/bin/sh");
        cmd.args(["-c", "echo bye-$((40+2)); exit 7"]);
        let (_dir, helper) = tty_helper();
        let term = tokio::task::spawn_blocking(move || {
            Term::spawn_with("t2".into(), "/".into(), cmd, (80, 24), callbacks(), &helper)
        })
        .await
        .unwrap()
        .unwrap();
        let (_, end) = term.read_text(None, crate::test_support::HANG).await;
        assert_eq!(end, ReadEnd::Exited(Some(7)));
        let frozen = {
            let term = term.clone();
            tokio::task::spawn_blocking(move || term.freeze()).await.unwrap().unwrap()
        };
        assert_eq!(frozen.exited, Some(Some(7)));
        std::mem::forget(term);
        let adopted = tokio::task::spawn_blocking(move || Term::adopt(frozen, callbacks()))
            .await
            .unwrap()
            .unwrap();
        assert!(!adopted.info().alive);
        let (read, end) = adopted.read_text(None, crate::test_support::HANG).await;
        assert_eq!(end, ReadEnd::Exited(Some(7)));
        assert!(String::from_utf8_lossy(&read).contains("bye-42"));
    }

    /// `term read --until` finds text that crosses a soft wrap: the whole-lines replay writes the
    /// wrapped line as one line.
    #[test]
    fn a_whole_lines_replay_finds_text_across_a_wrap() {
        let mut daemon = new_screen(20, 3).unwrap();
        // 20 columns wrap it after "re", the way a narrow pane split `claude-fake <session> ready`.
        daemon.vt_write(b"claude-fake 12345 ready");
        assert!(wheel_proto::TextFinder::new(" ready").feed(&replay("t", &daemon, true)));
        assert!(!wheel_proto::TextFinder::new(" ready").feed(&replay("t", &daemon, false)));
    }

    /// A terminal wider than wheeld's screen when the replay arrives puts the cursor on the row
    /// wheeld's screen has it on, under the wrapped line rather than one row past the text.
    #[test]
    fn a_wider_terminal_takes_the_cursor_on_its_row() {
        let mut daemon = new_screen(20, 5).unwrap();
        daemon.vt_write(b"aaaaaaaaaaaaaaaaaaaaBBBBBBBBBBBBBBBBBBBBcc\r\nxx\x1b[4;3Hz");
        let mut client = new_screen(40, 5).unwrap();
        client.vt_write(&replay("t", &daemon, false));
        let row_of = |t: &Terminal, text: &str| plain(t).lines().position(|l| l.contains(text));
        assert_eq!(row_of(&client, "xxz"), Some(client.cursor_y().unwrap() as usize));
    }
}
