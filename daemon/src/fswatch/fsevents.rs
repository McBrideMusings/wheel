//! The macOS backend: one FSEvents stream per watched folder, every stream delivering on one
//! serial dispatch queue, and one router thread that drops the copy a second stream sends when a
//! watched folder lies inside another. A stream starts when its folder is first watched and stops
//! when the last watch of it ends; no stream is ever restarted to take in another folder, so
//! watching a new folder never interrupts the ones already watched.
//!
//! Starting and stopping a stream are round trips to fseventsd, which can take seconds, so one
//! thread of their own makes them and no caller waits. A stream replays history from an event id
//! the daemon already held when its folder was watched (asking for the current one is a round trip
//! too), so nothing changed before it runs is missed; what had changed before the watch is dropped.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use fsevent_sys as fs;
use fsevent_sys::core_foundation as cf;
use notify::event::{CreateKind, DataChange, MetadataKind, ModifyKind, RemoveKind, RenameMode};
use notify::{EventKind, RecursiveMode};

/// One event as FSEvents gave it: the path, its flags and its id.
type Raw = (PathBuf, fs::FSEventStreamEventFlags, fs::FSEventStreamEventId);

pub(super) const KIND: notify::WatcherKind = notify::WatcherKind::Fsevent;

struct SendRef(*mut std::ffi::c_void);
// SAFETY: FSEvents streams and dispatch queues are documented as usable from any thread; a stream
// is only started, stopped and released by the stream thread.
unsafe impl Send for SendRef {}
unsafe impl Sync for SendRef {}

/// One watched folder: how many watches name it, and which stream is its own.
struct Folder {
    count: usize,
    id: u64,
    /// Cleared when the last watch ends, so a stream not yet started never is.
    wanted: Arc<AtomicBool>,
    /// Set while fseventsd refuses the folder's stream.
    failing: Arc<AtomicBool>,
}

/// A stream to start.
struct Start {
    id: u64,
    dir: PathBuf,
    /// An event id from no later than the watch, which the stream replays from.
    since: fs::FSEventStreamEventId,
    /// When the folder was watched.
    at: SystemTime,
    wanted: Arc<AtomicBool>,
    failing: Arc<AtomicBool>,
}

enum Order {
    Start(Start),
    Stop(u64),
}

/// Every watched folder, held under the hub's lock. The streams themselves belong to the thread
/// that takes `orders`.
pub(super) struct Streams {
    /// Every watched folder, as the file system names it.
    folders: HashMap<PathBuf, Folder>,
    orders: mpsc::Sender<Order>,
    next: u64,
}

/// The latest event id seen. Any id from the past serves as where a new stream replays from.
static LATEST: AtomicU64 = AtomicU64::new(0);

/// How long a stream fseventsd refused waits before it is tried again.
const RETRY: Duration = Duration::from_secs(1);

/// How far a file's change time may trail the clock.
const CLOCK_SLACK: Duration = Duration::from_secs(1);

/// How many delivered event ids the router keeps, to drop the copy a second stream sends when a
/// watched folder lies inside another watched folder.
const KEPT: usize = 4096;

extern "C" {
    fn FSEventStreamSetDispatchQueue(stream: fs::FSEventStreamRef, queue: *mut std::ffi::c_void);
    fn dispatch_queue_create(label: *const std::ffi::c_char, attr: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
}

/// The serial queue every stream delivers on.
fn queue() -> *mut std::ffi::c_void {
    static QUEUE: OnceLock<SendRef> = OnceLock::new();
    QUEUE
        .get_or_init(|| {
            // SAFETY: a static C string label and no attributes, which makes a serial queue.
            SendRef(unsafe { dispatch_queue_create(c"wheel.fsevents".as_ptr(), std::ptr::null_mut()) })
        })
        .0
}

fn kind(flags: fs::FSEventStreamEventFlags) -> EventKind {
    let has = |f: fs::FSEventStreamEventFlags| flags & f != 0;
    if has(fs::kFSEventStreamEventFlagItemCreated) {
        EventKind::Create(CreateKind::Any)
    } else if has(fs::kFSEventStreamEventFlagItemRemoved) {
        EventKind::Remove(RemoveKind::Any)
    } else if has(fs::kFSEventStreamEventFlagItemRenamed) {
        EventKind::Modify(ModifyKind::Name(RenameMode::Any))
    } else if has(fs::kFSEventStreamEventFlagItemModified) {
        EventKind::Modify(ModifyKind::Data(DataChange::Any))
    } else if has(fs::kFSEventStreamEventFlagItemInodeMetaMod) {
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any))
    } else {
        EventKind::Other
    }
}

/// Hand one FSEvents event to the hub.
fn deliver((path, flags, _id): Raw) {
    // An event naming no change to an item is FSEvents saying something under a folder changed
    // without saying what (it dropped events, say): a rescan.
    let kind = kind(flags);
    super::route(path, kind, kind == EventKind::Other);
}

/// What a stream's callback reads.
struct Context {
    events: mpsc::Sender<Vec<Raw>>,
    /// When its folder was watched.
    at: SystemTime,
    /// The current event id once the stream ran: an event up to it may be replayed history.
    replayed: Arc<AtomicU64>,
}

/// Whether what an event says of `path` happened before `at`: a replayed event of a change the
/// watch came after. A path that is gone is judged by its folder, which its going changed.
fn predates(path: &Path, at: SystemTime) -> bool {
    use std::os::unix::fs::MetadataExt;
    let at = at - CLOCK_SLACK;
    let changed = |p: &Path| {
        let meta = std::fs::symlink_metadata(p).ok()?;
        Some(SystemTime::UNIX_EPOCH + Duration::new(meta.ctime().try_into().ok()?, meta.ctime_nsec() as u32))
    };
    changed(path).or_else(|| changed(path.parent()?)).is_some_and(|c| c < at)
}

extern "C" fn release_context(info: *const std::ffi::c_void) {
    // SAFETY: `info` is the Box this module leaked into the stream's context; the stream calls
    // release once, as it is freed.
    unsafe { drop(Box::from_raw(info as *mut Context)) };
}

extern "C" fn callback(
    _stream: fs::FSEventStreamRef,
    info: *mut std::ffi::c_void,
    count: usize,
    paths: *mut std::ffi::c_void,
    flags: *const fs::FSEventStreamEventFlags,
    ids: *const fs::FSEventStreamEventId,
) {
    // SAFETY: FSEvents passes `count` C strings, flags and ids, and `info` is the live context.
    let (context, mut batch) = unsafe {
        let paths = paths as *const *const std::ffi::c_char;
        let batch: Vec<Raw> = (0..count)
            .map(|i| {
                let path = CStr::from_ptr(*paths.add(i)).to_string_lossy().into_owned();
                (PathBuf::from(path), *flags.add(i), *ids.add(i))
            })
            .collect();
        (&*(info as *const Context), batch)
    };
    let replayed = context.replayed.load(Ordering::SeqCst);
    // Dropped here, ahead of the router's copy check: the history's end mark carries the id of a
    // real event, and another stream may be delivering an old event this one must not hold back.
    batch.retain(|(path, flags, id)| {
        flags & fs::kFSEventStreamEventFlagHistoryDone == 0
            && (*id > replayed || kind(*flags) == EventKind::Other || !predates(path, context.at))
    });
    let _ = context.events.send(batch);
}

/// A stream over `job`'s folder, replaying from its event id and delivering on the shared queue;
/// running when this returns.
fn start(job: &Start, events: &mpsc::Sender<Vec<Raw>>) -> notify::Result<SendRef> {
    let dir = &job.dir;
    // SAFETY: Core Foundation and FSEvents calls on objects made here; the path and array are
    // released once the stream, which retains them, is made.
    unsafe {
        let mut err: cf::CFErrorRef = std::ptr::null_mut();
        let path = cf::str_path_to_cfstring_ref(&dir.to_string_lossy(), &mut err);
        if path.is_null() {
            cf::CFRelease(err as cf::CFRef);
            return Err(notify::Error::path_not_found().add_path(dir.to_path_buf()));
        }
        let paths = cf::CFArrayCreateMutable(cf::kCFAllocatorDefault, 0, &cf::kCFTypeArrayCallBacks);
        cf::CFArrayAppendValue(paths, path);
        cf::CFRelease(path);
        let replayed = Arc::new(AtomicU64::new(u64::MAX));
        let context = Box::into_raw(Box::new(Context { events: events.clone(), at: job.at, replayed: replayed.clone() }));
        let stream_context = fs::FSEventStreamContext {
            version: 0,
            info: context as *mut std::ffi::c_void,
            retain: None,
            release: Some(release_context),
            copy_description: None,
        };
        let stream = fs::FSEventStreamCreate(
            cf::kCFAllocatorDefault,
            callback,
            &stream_context,
            paths,
            job.since,
            0.0,
            fs::kFSEventStreamCreateFlagFileEvents | fs::kFSEventStreamCreateFlagNoDefer,
        );
        cf::CFRelease(paths);
        if stream.is_null() {
            return Err(notify::Error::generic(&format!("FSEvents made no stream for {}", dir.display())));
        }
        FSEventStreamSetDispatchQueue(stream, queue());
        if fs::FSEventStreamStart(stream) == 0 {
            fs::FSEventStreamInvalidate(stream);
            fs::FSEventStreamRelease(stream);
            return Err(notify::Error::generic(&format!("FSEvents would not start a stream for {}", dir.display())));
        }
        let now = fs::FSEventsGetCurrentEventId();
        replayed.store(now, Ordering::SeqCst);
        LATEST.fetch_max(now, Ordering::SeqCst);
        Ok(SendRef(stream))
    }
}

/// Stop a stream, delivering what FSEvents still holds for it first.
fn stop(stream: SendRef) {
    // SAFETY: a stream `start` made and started, stopped and freed once.
    unsafe {
        fs::FSEventStreamFlushSync(stream.0);
        fs::FSEventStreamStop(stream.0);
        fs::FSEventStreamInvalidate(stream.0);
        fs::FSEventStreamRelease(stream.0);
    }
}

/// Stand-ins for a system slow to start a stream, or refusing one, and what is running.
#[cfg(test)]
pub(super) mod test_system {
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::{Mutex, MutexGuard};

    static GATE: Mutex<()> = Mutex::new(());
    pub(in super::super) static REFUSED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
    pub(in super::super) static RUNNING: Mutex<Vec<(u64, PathBuf)>> = Mutex::new(Vec::new());

    /// No stream starts while this is held.
    pub(in super::super) fn hold() -> MutexGuard<'static, ()> {
        GATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn refused(dir: &std::path::Path) -> bool {
        REFUSED.lock().unwrap().as_ref().is_some_and(|r| r.contains(dir))
    }
}

/// Start `job`'s stream if it is still wanted. Gives `job` back when fseventsd refused it, after
/// telling the folder's watchers the first time.
fn attempt(job: Start, running: &mut HashMap<u64, SendRef>, events: &mpsc::Sender<Vec<Raw>>) -> Option<Start> {
    #[cfg(test)]
    drop(test_system::hold());
    if !job.wanted.load(Ordering::SeqCst) {
        return None;
    }
    let started = start(&job, events);
    #[cfg(test)]
    let started = match started {
        Ok(stream) if test_system::refused(&job.dir) => {
            stop(stream);
            Err(notify::Error::generic("refused by the test"))
        }
        other => other,
    };
    match started {
        Ok(stream) => {
            job.failing.store(false, Ordering::SeqCst);
            running.insert(job.id, stream);
            #[cfg(test)]
            test_system::RUNNING.lock().unwrap().push((job.id, job.dir.clone()));
            None
        }
        Err(e) => {
            if !job.failing.swap(true, Ordering::SeqCst) {
                tracing::error!(dir = %job.dir.display(), error = %e, "cannot watch a folder; trying again every second");
                super::fail(&job.dir, &e);
            }
            Some(job)
        }
    }
}

/// The thread that starts and stops every stream, in the order asked.
fn run(orders: mpsc::Receiver<Order>, events: mpsc::Sender<Vec<Raw>>) {
    let mut running = HashMap::new();
    let mut refused: Vec<Start> = Vec::new();
    let mut retried = Instant::now();
    loop {
        let order = if refused.is_empty() {
            orders.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            orders.recv_timeout(RETRY.saturating_sub(retried.elapsed()))
        };
        match order {
            Ok(Order::Start(job)) => refused.extend(attempt(job, &mut running, &events)),
            Ok(Order::Stop(id)) => {
                refused.retain(|job| job.id != id);
                if let Some(stream) = running.remove(&id) {
                    stop(stream);
                    #[cfg(test)]
                    test_system::RUNNING.lock().unwrap().retain(|(r, _)| *r != id);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if retried.elapsed() >= RETRY {
            retried = Instant::now();
            refused = std::mem::take(&mut refused)
                .into_iter()
                .filter_map(|job| attempt(job, &mut running, &events))
                .collect();
        }
    }
}

impl Streams {
    pub(super) fn new() -> Streams {
        // The one round trip a caller makes, as wheeld sets its first watch while it starts.
        // SAFETY: takes nothing and returns a number.
        LATEST.fetch_max(unsafe { fs::FSEventsGetCurrentEventId() }, Ordering::SeqCst);
        let (events, rx) = mpsc::channel::<Vec<Raw>>();
        std::thread::Builder::new()
            .name("wheel fsevents route".into())
            .spawn(move || {
                let (mut seen, mut order) = (HashSet::new(), VecDeque::new());
                for batch in rx {
                    for raw in batch {
                        LATEST.fetch_max(raw.2, Ordering::SeqCst);
                        if !seen.insert(raw.2) {
                            continue;
                        }
                        order.push_back(raw.2);
                        if order.len() > KEPT {
                            if let Some(old) = order.pop_front() {
                                seen.remove(&old);
                            }
                        }
                        deliver(raw);
                    }
                }
            })
            .expect("could not start the file-event router");
        let (orders, taken) = mpsc::channel();
        std::thread::Builder::new()
            .name("wheel fsevents streams".into())
            .spawn(move || run(taken, events))
            .expect("could not start the file-event stream thread");
        Streams { folders: HashMap::new(), orders, next: 0 }
    }

    /// One more watch of `real`, without waiting for its stream. An FSEvents stream always covers
    /// the whole tree, so `mode` only decides, in the hub, which events a watch is handed. Fails
    /// for a folder whose stream fseventsd is refusing now, so no caller counts on it.
    pub(super) fn add(&mut self, real: &Path, _mode: RecursiveMode) -> notify::Result<()> {
        if let Some(folder) = self.folders.get_mut(real) {
            if folder.failing.load(Ordering::SeqCst) {
                return Err(notify::Error::generic(&format!("FSEvents would not start a stream for {}", real.display())));
            }
            folder.count += 1;
            return Ok(());
        }
        self.next += 1;
        let (wanted, failing) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        self.folders.insert(real.to_path_buf(), Folder { count: 1, id: self.next, wanted: wanted.clone(), failing: failing.clone() });
        let job = Start {
            id: self.next,
            dir: real.to_path_buf(),
            since: LATEST.load(Ordering::SeqCst),
            at: SystemTime::now(),
            wanted,
            failing,
        };
        self.orders.send(Order::Start(job)).map_err(|_| notify::Error::generic("the file-event stream thread has stopped"))
    }

    pub(super) fn remove(&mut self, real: &Path, _mode: RecursiveMode) {
        let Some(folder) = self.folders.get_mut(real) else { return };
        folder.count -= 1;
        if folder.count == 0 {
            if let Some(folder) = self.folders.remove(real) {
                folder.wanted.store(false, Ordering::SeqCst);
                let _ = self.orders.send(Order::Stop(folder.id));
            }
        }
    }

    /// Whether the system is watching `real` for the hub.
    #[cfg(test)]
    pub(super) fn watching(&self, real: &Path) -> bool {
        self.folders.contains_key(real)
    }
}
