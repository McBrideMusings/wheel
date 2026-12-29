//! Files a client sends to an agent pane, so a photo or document on a phone reaches the agent
//! running on this machine. `PUT /uploads/<pane>/<name>` streams the request body into the pane's
//! own directory, `uploads/<pane>/` under the instance directory, and answers with the file's
//! absolute path, which the client puts in its message for the agent to read with its own tools.
//! `DELETE /uploads/<pane>/<stored name>` takes one back. The directory goes when the pane's
//! content is closed or replaced, and a restore removes those of panes its layout no longer names.
//!
//! An upload is refused, never something already there deleted, when it would take a pane's
//! uploads past [`PANE_MAX_BYTES`] or leave the disk under [`FREE_FLOOR_BYTES`] free: a path the
//! agent was sent stays readable until the person takes it back or closes the pane.
//!
//! Only a native client gets here: the request needs the token in a bearer header, and any
//! `Origin` is refused, so an artifact page (whose cookie is scoped to its own folder) cannot.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Extension, Json, Router};
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use wheel_proto::plain_name;

use crate::server::{AppState, Listener};

/// How long an upload may go without a byte before it is dropped, so a phone that lost its
/// network holds no file and no task for ever.
const IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// The most a pane's uploads may hold together: ten files at the per-file limit.
const PANE_MAX_BYTES: u64 = 1 << 30;
/// The free space an upload must leave on the disk that holds the uploads.
const FREE_FLOOR_BYTES: u64 = 2 << 30;

/// Which limit an upload meets first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    File,
    Pane,
    Disk,
}

/// How many bytes an upload to a pane whose uploads hold `used` may take, with `free` bytes free
/// on the disk and a file limit of `file`, and which limit that is.
fn room(used: u64, free: u64, file: u64) -> (u64, Bound) {
    let pane = PANE_MAX_BYTES.saturating_sub(used);
    let disk = free.saturating_sub(FREE_FLOOR_BYTES);
    if disk < pane && disk < file {
        (disk, Bound::Disk)
    } else if pane < file {
        (pane, Bound::Pane)
    } else {
        (file, Bound::File)
    }
}

fn mb(bytes: u64) -> u64 {
    bytes >> 20
}

/// The answer to an upload that would pass `bound`.
fn over(bound: Bound, pane: &str, used: u64, free: u64, file: u64) -> (StatusCode, String) {
    match bound {
        Bound::File => (StatusCode::PAYLOAD_TOO_LARGE, format!("over {} MB", mb(file))),
        Bound::Pane => (
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "{pane}'s uploads hold {} MB of the {} MB a pane keeps; remove one first",
                mb(used),
                mb(PANE_MAX_BYTES)
            ),
        ),
        Bound::Disk => (
            StatusCode::INSUFFICIENT_STORAGE,
            format!(
                "the disk has {} MB free and uploads leave {} MB",
                mb(free),
                mb(FREE_FLOOR_BYTES)
            ),
        ),
    }
}

/// The bytes the files in `dir` hold; 0 when it does not exist yet.
fn held(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

/// The bytes free to this user on the disk holding `path`; none when it cannot be read.
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a NUL-terminated path and `stat` a buffer statvfs fills.
    if unsafe { libc::statvfs(c.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

/// The bytes free on the disk holding `dir`; when that cannot be read, said in the log and taken
/// as no limit, since a disk that cannot be asked fails the write itself.
fn disk_free(dir: &Path) -> u64 {
    free_bytes(dir).unwrap_or_else(|| {
        tracing::warn!(dir = %dir.display(), error = %std::io::Error::last_os_error(), "cannot read the disk's free space; uploads go unchecked against it");
        u64::MAX
    })
}

/// A number no other call in this process got, for the names of files on their way in or out.
fn next_serial() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The routes, each with no body limit of axum's own: [`put_upload`] counts against the room
/// [`room`] gives as the body streams in.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/uploads/{pane}/{name}",
            put(put_upload).delete(delete_upload),
        )
        .layer(DefaultBodyLimit::disable())
        .with_state(state)
}

impl AppState {
    fn uploads_root(&self) -> PathBuf {
        self.instance_dir.join("uploads")
    }

    /// Pane `pane`'s upload directory. Refused unless the id is one plain name, since it becomes a
    /// directory name.
    fn pane_uploads_dir(&self, pane: &str) -> Result<PathBuf, String> {
        plain_name("a pane id", pane)?;
        Ok(self.uploads_root().join(pane))
    }

    /// The directory every pane's uploads go under, made now so an agent may be given it to read:
    /// Claude Code drops an `--add-dir` that does not exist when it starts, and a pane's own
    /// directory is renamed away when the content the agent replaces is dropped, after the agent
    /// starts. None when it cannot be made.
    pub(crate) fn agent_uploads_dir(&self) -> Option<PathBuf> {
        let dir = self.uploads_root();
        match std::fs::create_dir_all(&dir) {
            Ok(()) => Some(dir),
            Err(e) => {
                tracing::warn!(dir = %dir.display(), error = %e, "cannot make the upload directory");
                None
            }
        }
    }

    /// Delete everything uploaded to `pane`. Called with the spaces lock held, so the directory is
    /// renamed away at once and the tree deleted on a thread of its own.
    pub(crate) fn drop_uploads(&self, pane: &str) {
        let Ok(dir) = self.pane_uploads_dir(pane) else {
            return;
        };
        let gone = self
            .uploads_root()
            .join(format!(".gone-{pane}-{}", next_serial()));
        match std::fs::rename(&dir, &gone) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                tracing::warn!(%pane, dir = %dir.display(), error = %e, "could not remove the pane's uploads");
                return;
            }
        }
        let pane = pane.to_string();
        std::thread::spawn(move || match std::fs::remove_dir_all(&gone) {
            Ok(()) => tracing::info!(%pane, dir = %dir.display(), "removed the pane's uploads"),
            Err(e) => {
                tracing::warn!(%pane, dir = %gone.display(), error = %e, "could not remove the pane's uploads")
            }
        });
    }

    /// Remove every entry under `uploads/` that no pane in `named` owns: a directory left by a
    /// crash, by a removal a stop cut short, or by a deleted layout whose pane ids start again.
    /// Called once, on restore, with every pane the loaded layout names.
    pub(crate) fn sweep_uploads(&self, named: &HashSet<&str>) {
        let root = self.uploads_root();
        let Ok(entries) = std::fs::read_dir(&root) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if named.contains(name.as_str()) {
                continue;
            }
            match std::fs::remove_dir_all(entry.path()) {
                Ok(()) => {
                    tracing::info!(dir = %entry.path().display(), "removed uploads no pane owns")
                }
                Err(e) => {
                    tracing::warn!(dir = %entry.path().display(), error = %e, "could not remove uploads no pane owns")
                }
            }
        }
    }
}

/// The name an upload is stored under, from the one the client sent: its last path component, with
/// leading dots and dashes, control characters and colons dropped, each run of whitespace made one
/// `_` (the path goes into a message as plain text, where a space would split it), cut to 200
/// bytes. A name with nothing left becomes `upload`.
fn stored_name(sent: &str) -> String {
    let last = sent.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control() && *c != ':')
        .collect();
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join("_");
    let trimmed = joined.trim_start_matches(['.', '-']);
    // Names are limited in bytes (255 on APFS), and `<n>-` goes in front: cut at 200 bytes, on a
    // character boundary.
    let mut cut = String::new();
    for c in trimmed.chars() {
        if cut.len() + c.len_utf8() > 200 {
            break;
        }
        cut.push(c);
    }
    if cut.is_empty() {
        "upload".into()
    } else {
        cut
    }
}

pub(crate) fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
}

fn refuse(pane: &str, status: StatusCode, why: String) -> Response {
    tracing::warn!(%pane, status = status.as_u16(), %why, "upload refused");
    (status, why).into_response()
}

/// Checks shared by both routes: the token, the pane id, and that the pane is an agent pane.
fn admit(
    state: &AppState,
    listener: Listener,
    headers: &HeaderMap,
    pane: &str,
) -> Result<PathBuf, Box<Response>> {
    let via = format!("uploads {pane}");
    if let Err(status) = state.admit(&via, headers, bearer(headers), listener) {
        return Err(Box::new(status.into_response()));
    }
    let dir = state
        .pane_uploads_dir(pane)
        .map_err(|why| Box::new(refuse(pane, StatusCode::BAD_REQUEST, why)))?;
    if !state.is_agent_pane(pane) {
        return Err(Box::new(refuse(
            pane,
            StatusCode::NOT_FOUND,
            format!("no agent pane {pane}"),
        )));
    }
    Ok(dir)
}

#[derive(serde::Serialize)]
struct Stored {
    path: String,
    name: String,
    bytes: u64,
}

async fn put_upload(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath((pane, sent)): UrlPath<(String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let dir = match admit(&state, listener, &headers, &pane) {
        Ok(dir) => dir,
        Err(response) => return *response,
    };
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let used = held(&dir);
    let free = disk_free(&state.instance_dir);
    let file = state.upload_limit();
    let (limit, bound) = room(used, free, file);
    let too_big = || over(bound, &pane, used, free, file);
    if declared.is_some_and(|n| n > limit) {
        let (status, why) = too_big();
        return refuse(&pane, status, why);
    }
    // The bytes land in a staging directory first, so a pane closed while they stream in takes
    // nothing half-written with it, and a crash's leftovers go with the restore sweep (no pane is
    // called `.partial`).
    let staging = state.uploads_root().join(".partial");
    if let Err(e) = tokio::fs::create_dir_all(&staging).await {
        return refuse(
            &pane,
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot make {}: {e}", staging.display()),
        );
    }
    let started = Instant::now();
    let name = stored_name(&sent);
    // Removed however the handler ends, a connection that drops mid-body included (hyper then
    // drops this future before any line below runs).
    let partial = Partial(staging.join(next_serial().to_string()));
    let received = match receive(body, &partial.0, limit, too_big).await {
        Ok(n) => n,
        Err((status, why)) => return refuse(&pane, status, why),
    };
    // Placed under the spaces lock, which closing a pane holds while it removes the pane's
    // uploads: a pane that went while the bytes streamed in gets nothing.
    let placed = {
        let spaces = state.spaces.lock().unwrap();
        // Other uploads may have finished while this one streamed in: the pane's total and the
        // disk's free space (which already counts this one's bytes) are read again.
        let now = held(&dir);
        let free_now = disk_free(&state.instance_dir);
        if !crate::spaces::is_agent_pane(&spaces, &pane) {
            Err((
                StatusCode::NOT_FOUND,
                format!("agent pane {pane} closed during the upload"),
            ))
        } else if now + received > PANE_MAX_BYTES {
            Err(over(Bound::Pane, &pane, now, free_now, file))
        } else if free_now < FREE_FLOOR_BYTES {
            Err(over(Bound::Disk, &pane, now, free_now + received, file))
        } else if let Err(e) = std::fs::create_dir_all(&dir) {
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("cannot make {}: {e}", dir.display()),
            ))
        } else {
            place(&partial.0, &dir, &name).ok_or((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("cannot store {name}"),
            ))
        }
    };
    let path = match placed {
        Ok(path) => path,
        Err((status, why)) => return refuse(&pane, status, why),
    };
    let stored = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    tracing::info!(
        %pane, path = %path.display(), bytes = received,
        ms = started.elapsed().as_millis() as u64, "upload stored"
    );
    (
        StatusCode::CREATED,
        Json(Stored {
            path: path.display().to_string(),
            name: stored,
            bytes: received,
        }),
    )
        .into_response()
}

/// Stream `body` into `to`, refusing with `too_big` once it passes `limit` bytes.
async fn receive(
    body: Body,
    to: &Path,
    limit: u64,
    too_big: impl Fn() -> (StatusCode, String),
) -> Result<u64, (StatusCode, String)> {
    let mut file = tokio::fs::File::create(to).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot write: {e}"),
        )
    })?;
    let mut stream = body.into_data_stream();
    let mut received: u64 = 0;
    loop {
        let next = tokio::time::timeout(IDLE, stream.next())
            .await
            .map_err(|_| {
                (
                    StatusCode::REQUEST_TIMEOUT,
                    format!("no bytes for {} seconds", IDLE.as_secs()),
                )
            })?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                format!("the upload broke off: {e}"),
            )
        })?;
        received += chunk.len() as u64;
        if received > limit {
            return Err(too_big());
        }
        file.write_all(&chunk).await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("cannot write: {e}"),
            )
        })?;
    }
    file.flush().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot write: {e}"),
        )
    })?;
    Ok(received)
}

/// A file being received, deleted when this goes.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Link the finished `partial` as the first free `<n>-<name>` in `dir`; the caller removes
/// `partial`. A hard link claims the name only when nothing holds it, so two uploads at once never
/// take the same one.
fn place(partial: &Path, dir: &Path, name: &str) -> Option<PathBuf> {
    for n in 1..10_000 {
        let target = dir.join(format!("{n}-{name}"));
        match std::fs::hard_link(partial, &target) {
            Ok(()) => return Some(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                tracing::warn!(target = %target.display(), error = %e, "cannot place an upload");
                return None;
            }
        }
    }
    None
}

async fn delete_upload(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath((pane, stored)): UrlPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let dir = match admit(&state, listener, &headers, &pane) {
        Ok(dir) => dir,
        Err(response) => return *response,
    };
    if let Err(why) = plain_name("an uploaded file's name", &stored) {
        return refuse(&pane, StatusCode::BAD_REQUEST, why);
    }
    let path = dir.join(&stored);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => {
            tracing::info!(%pane, path = %path.display(), "upload deleted");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            refuse(&pane, StatusCode::NOT_FOUND, format!("no upload {stored}"))
        }
        Err(e) => refuse(
            &pane,
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot delete {stored}: {e}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_is_the_tightest_of_file_pane_and_disk() {
        const FILE: u64 = 100 << 20;
        let plenty = u64::MAX;
        assert_eq!(room(0, plenty, FILE), (FILE, Bound::File));
        assert_eq!(room(PANE_MAX_BYTES - 5, plenty, FILE), (5, Bound::Pane));
        assert_eq!(room(PANE_MAX_BYTES + 5, plenty, FILE), (0, Bound::Pane));
        assert_eq!(room(0, FREE_FLOOR_BYTES + 7, FILE), (7, Bound::Disk));
        assert_eq!(room(0, FREE_FLOOR_BYTES / 2, FILE), (0, Bound::Disk));
        assert_eq!(room(PANE_MAX_BYTES - 5, FREE_FLOOR_BYTES + 3, FILE), (3, Bound::Disk));
        assert_eq!(room(0, plenty, 25 << 20), (25 << 20, Bound::File));
        assert_eq!(over(Bound::File, "p1", 0, 0, 25 << 20).1, "over 25 MB");
        assert_eq!(over(Bound::Disk, "p1", 0, 3 << 20, FILE).0, StatusCode::INSUFFICIENT_STORAGE);
        assert!(over(Bound::Pane, "p1", 1000 << 20, 0, FILE).1.starts_with("p1's uploads hold 1000 MB of the 1024 MB"));
    }

    #[test]
    fn a_sent_name_keeps_only_a_safe_last_component() {
        assert_eq!(stored_name("IMG_2041.jpg"), "IMG_2041.jpg");
        assert_eq!(stored_name("../../etc/passwd"), "passwd");
        assert_eq!(stored_name("a\\b\\c.txt"), "c.txt");
        assert_eq!(stored_name(".env"), "env");
        assert_eq!(stored_name("--rf"), "rf");
        assert_eq!(stored_name(".."), "upload");
        assert_eq!(stored_name(""), "upload");
        assert_eq!(stored_name("a\u{0}bc:d"), "abcd");
        assert_eq!(stored_name("  My Photo  (2).jpg "), "My_Photo_(2).jpg");
        assert_eq!(stored_name(&"x".repeat(300)).len(), 200);
        let wide = stored_name(&"写".repeat(100));
        assert!(
            wide.len() <= 200 && wide.chars().all(|c| c == '写'),
            "{wide}"
        );
    }
}
