use std::fs;
use std::path::Path;
use std::sync::Mutex;

pub(crate) enum LoadStatus<T> {
    Missing,
    Ok(T),
    Corrupt,
}

/// Loads `path`, backing up any corrupt primary to `corrupt` and restoring from `backup`
/// (whether primary was corrupt or missing).
pub(crate) fn load_with_backup<T>(
    path: &Path,
    backup: &Path,
    corrupt: &Path,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> LoadStatus<T> {
    let primary_exists = path.exists();
    if primary_exists {
        if let Ok(bytes) = fs::read(path)
            && let Some(val) = parse(&bytes)
        {
            return LoadStatus::Ok(val);
        }
        let _ = fs::copy(path, corrupt);
    }
    if backup.exists()
        && let Ok(bytes) = fs::read(backup)
        && let Some(val) = parse(&bytes)
    {
        let _ = fs::copy(backup, path);
        return LoadStatus::Ok(val);
    }
    if primary_exists {
        LoadStatus::Corrupt
    } else {
        LoadStatus::Missing
    }
}

/// Atomically writes `bytes` to `path` via a `.json.tmp` sibling, copying any existing `path` to
/// `backup` first. Caller must already hold any cross-thread store lock.
pub(crate) fn save_atomic_bytes(
    path: &Path,
    backup: Option<&Path>,
    bytes: &[u8],
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Some(bak) = backup
        && path.exists()
    {
        keep_as_backup(path, bak);
    }
    fs::rename(&tmp, path)
}

/// Makes `bak` hold the current `path` before `path` is replaced by a rename.
///
/// A hard link costs nothing, where a copy rewrote the whole file (a large `library.json`) on
/// every save. The rename that follows gives `path` a new inode, so the two only share one for
/// that moment and a later in-place edit of `path` never reaches `bak`. File systems without
/// hard links fall back to the copy.
///
/// Never writes into an existing `bak`: if an earlier rename failed it may still be a link to
/// `path`, and copying onto it would truncate the primary. When it can't be removed, the old
/// backup is kept.
fn keep_as_backup(path: &Path, bak: &Path) {
    match fs::remove_file(bak) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return,
    }
    if fs::hard_link(path, bak).is_err() && !bak.exists() {
        let _ = fs::copy(path, bak);
    }
}

pub(crate) fn save_atomic_locked(
    lock: &Mutex<()>,
    path: &Path,
    backup: Option<&Path>,
    bytes: &[u8],
) -> std::io::Result<()> {
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    save_atomic_bytes(path, backup, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn backup_holds_the_previous_save_and_ignores_later_in_place_edits() {
        let dir = TempDir::new("json-store-bak");
        let path = dir.join("data.json");
        let bak = dir.join("data.json.bak");

        save_atomic_bytes(&path, Some(&bak), b"one").unwrap();
        assert!(!bak.exists(), "nothing to back up on the first save");
        save_atomic_bytes(&path, Some(&bak), b"two").unwrap();
        save_atomic_bytes(&path, Some(&bak), b"three").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"three");
        assert_eq!(fs::read(&bak).unwrap(), b"two");
        assert!(!path.with_extension("json.tmp").exists());

        // The backup is a separate file once the save is done: rewriting the primary in place
        // (an editor, a crash mid-write) must leave it alone.
        fs::write(&path, b"garbage").unwrap();
        assert_eq!(fs::read(&bak).unwrap(), b"two");

        let status = load_with_backup(&path, &bak, &dir.join("data.json.corrupt"), |b| {
            (b != b"garbage").then(|| b.to_vec())
        });
        assert!(matches!(status, LoadStatus::Ok(ref v) if v == b"two"));
        assert_eq!(fs::read(&path).unwrap(), b"two");
    }
}
