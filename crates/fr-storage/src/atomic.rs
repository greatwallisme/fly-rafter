//! Atomic whole-file replacement for the JSON unit backend (the dsh
//! `storage-json` `atomic.ts` protocol).
//!
//! The write path lays down a same-directory temp file, fsyncs it,
//! renames it over the target, and fsyncs the parent directory so the
//! new entry is crash-durable. Replacement is the intended semantic: a
//! unit file has exactly one writer per process and last-write-wins is
//! correct, unlike a session-log's no-clobber link protocol.

use std::fs::File;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use uuid::Uuid;

/// Durably replaces `path` with `data`.
///
/// # Errors
///
/// Propagates the temp-file write, fsync, rename, or directory-fsync
/// failure; the temp file is removed on any failure.
pub fn write_atomic(path: &Path, data: &str) -> std::io::Result<()> {
    let directory = path.parent().ok_or_else(|| {
        std::io::Error::other(format!(
            "{}: no parent directory for the temp sibling",
            path.display()
        ))
    })?;
    let tmp = directory.join(format!(".{}.tmp", Uuid::new_v4()));
    let publish = || -> std::io::Result<()> {
        {
            let mut file = create_owner_only(&tmp)?;
            file.write_all(data.as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&tmp, path)?;
        fsync_directory(directory)?;
        Ok(())
    };
    match publish() {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&tmp);
            Err(error)
        }
    }
}

/// Creates the temp file with owner-only permissions in one syscall
/// (the dsh `open(tmp, 'wx', 0o600)`).
///
/// The mode is handed to `open` itself, so the file never exists under
/// the umask-widened default mode: a post-hoc `chmod` would leave a
/// window where another user could read the temp copy, and it would act
/// on whatever the path names by then rather than on the descriptor this
/// call created.
///
/// # Errors
///
/// The create refusal.
fn create_owner_only(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)
}

/// Fsyncs a POSIX directory so a just-renamed entry is crash-durable.
/// Windows rejects directory opens, so it keeps the rename-level
/// durability, and dsh returns early there too.
///
/// # Errors
///
/// Propagates the directory open and the fsync failure: a directory that
/// cannot be opened is a durability failure, not a filesystem that opted
/// out (the dsh `fsyncDirectory`, which lets both `open` and `sync` throw).
fn fsync_directory(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        // `File::open` builds the C string the syscall needs; handing
        // `OsStr::as_encoded_bytes()` to `libc::open` directly would read
        // past the slice, since those bytes carry no terminator.
        let directory = File::open(path)?;
        directory.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_replaces_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("fr-storage-atomic-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let path = dir.join("unit.json");
        write_atomic(&path, "{\"a\":1}\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            "{\"a\":1}\n"
        );
        write_atomic(&path, "{\"a\":2}\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            "{\"a\":2}\n"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert_eq!(leftovers.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_rejects_a_directory_target() {
        let dir = std::env::temp_dir().join(format!("fr-storage-atomic-d-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("unit.json")).unwrap_or_else(|e| panic!("{e}"));
        let error = write_atomic(&dir.join("unit.json"), "{}\n").unwrap_err();
        assert_ne!(error.to_string(), "");
        std::fs::remove_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    }

    /// A directory that cannot be opened is a durability failure, not a
    /// filesystem that opted out of directory fsync.
    #[cfg(unix)]
    #[test]
    fn fsync_directory_refuses_a_missing_directory() {
        let dir = std::env::temp_dir().join(format!("fr-storage-gone-{}", Uuid::new_v4()));
        let error = fsync_directory(&dir).unwrap_err();
        assert_ne!(error.to_string(), "");
    }
}
