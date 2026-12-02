//! Writing a file only its owner can read, whole or not at all.
//!
//! Every byte goes into a staging file created with mode 0600, then a rename puts it in place: a
//! reader sees the old file or the new one, never half, and no other user can read either, even
//! while it is written. The rename replaces the file, so one made earlier with a looser mode is
//! 0600 after the next write.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Write `bytes` to `path` through a staging file beside it, named for this process and write, so
/// two writers never share one.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_through(&staging(path)?, path, bytes)
}

/// Write `bytes` to `path` through `staged`, a path on the same file system. A file left at
/// `staged` by an earlier write is removed first, so its mode never carries over.
pub(crate) fn write_through(staged: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let _ = std::fs::remove_file(staged);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(staged)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| std::fs::rename(staged, path));
    if written.is_err() {
        let _ = std::fs::remove_file(staged);
    }
    written
}

fn staging(path: &Path) -> std::io::Result<PathBuf> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{} names no file", path.display()))
    })?;
    Ok(path.with_file_name(format!(
        ".{}.{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_new_file_is_owner_only_under_a_permissive_umask() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spaces.json");
        // SAFETY: umask only changes this process's file-creation mask.
        let old = unsafe { libc::umask(0o022) };
        let result = write(&path, b"{}");
        unsafe { libc::umask(old) };
        result.unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"{}");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("spaces.json")], "no staging file is left");
    }

    #[test]
    fn a_world_readable_file_is_tightened_by_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spaces.json");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write(&path, b"new").unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn a_stale_world_readable_staging_file_is_not_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key.pem");
        let staged = dir.path().join("key.pem.part");
        std::fs::write(&staged, "stale").unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_through(&staged, &path, b"fresh").unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"fresh");
        assert!(!staged.exists());
    }
}
