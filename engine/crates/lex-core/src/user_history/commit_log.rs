//! The commit log (`commit-log.jsonl`): one JSONL line per confirmed
//! conversion, the primary data for replay-window / acceptance-rate
//! measurement. Diagnostics only — an append failure never breaks the commit
//! path (the caller logs and moves on).
//!
//! **Privacy contract with `clear` (#313 / #287).** A line holds the user's
//! input text, so a clear must not be followed by a line that was decided
//! before it. Two pieces make that structural rather than a matter of caller
//! discipline:
//!
//! - **Generation.** [`CommitLog::wipe`] bumps `generation` and unlinks (or
//!   truncates) the file in *one* critical section of the caller's mutex.
//!   Lines can only be appended through a [`PendingLines`] ticket, which
//!   carries the generation read when the batch was staged;
//!   [`CommitLog::append`] compares it with the live value *inside the same
//!   mutex section as the write* and drops the lines when a wipe happened in
//!   between ([`Appended::Stale`]). Every append is therefore entirely before
//!   or entirely after a wipe.
//! - **No ticket, no write.** `PendingLines` has private fields, no public
//!   constructor, no `Clone`, and is `#[must_use]`; only `stage_*` makes one,
//!   so a line cannot be appended with another batch's generation.
//!
//! **Suspension.** From its commit point until every file is erased, a wipe
//! also refuses *new* lines ([`CommitLog::set_suspended`]): the next start of an
//! unfinished wipe erases this file unread ([`super::wipe`]), so it must hold
//! nothing decided after the wipe. The generation drops lines decided before;
//! the suspension drops lines decided during. Both are read in the mutex
//! section that writes.
//!
//! **Regular files only.** The log is opened by name for append and for the
//! wipe's truncate fallback, so both go through `persist::regular_only`: a
//! symlink is never written through (its target is not ours) and a FIFO never
//! blocks the caller. The wipe unlinks a symlink itself and reports `Err`,
//! because the target still holds the lines.
//!
//! **Lock order: wal -> commit_log (one way).** `CommitLog` is plain file I/O
//! behind a caller-owned `Mutex`; none of its methods takes the wal lock. The
//! wal guard parameters are *witnesses* (as in `deletion_gen_under_wal_lock`)
//! that the caller already holds it, not something taken here.
//!
//! Read positions: a batch with a WAL frame reads the
//! generation under the wal lock ([`CommitLog::stage_under_wal`]) so its
//! learning and its log lines share one linearization point with `clear`
//! (which holds the wal lock from before its commit point); a batch with no
//! frame (`learn == false` only) never takes the wal lock and reads the
//! generation when it has assembled its lines ([`CommitLog::stage_unlearned`]).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

use crate::persist::{ensure_parent_dir, regular_only, remove_name, Removed};
use crate::user_history::wal::HistoryWal;
use crate::user_history::wipe::Leftovers;

/// The commit log's path for a given checkpoint path (same directory).
pub fn path_for(checkpoint_path: &Path) -> PathBuf {
    checkpoint_path.with_file_name("commit-log.jsonl")
}

/// Lazily-opened append handle for the commit log, mirroring `HistoryWal`.
pub struct CommitLog {
    path: PathBuf,
    file: Option<File>,
    /// Bumped by [`wipe`](Self::wipe), compared in [`append`](Self::append).
    /// The value under the caller's mutex is the only copy.
    generation: u64,
    /// Lines are refused because a full wipe has not finished (module doc).
    suspended: bool,
}

/// Lines decided in one batch plus the generation they were decided in.
/// Constructed only by [`CommitLog::stage_under_wal`] and
/// [`CommitLog::stage_unlearned`]; consumed by [`CommitLog::append`].
#[must_use = "staged lines are dropped unless passed to CommitLog::append"]
pub struct PendingLines {
    generation: u64,
    lines: Vec<String>,
}

/// Outcome of [`CommitLog::append`] when no I/O error occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appended {
    /// The lines were written (or there were none).
    Written,
    /// A wipe happened after the lines were staged: they were deliberately
    /// dropped, never written.
    Stale,
    /// A wipe is unfinished: dropped, never written.
    Suspended,
}

/// Erase the commit log for a wipe, without needing an open [`CommitLog`].
///
/// A symlink at the name is unlinked and its target left alone: the lines are
/// still on disk there, so it counts as left over (the next append writes a
/// regular file at the name).
///
/// If the unlink fails (an external reader, an unwritable parent dir) the file
/// is truncated and synced instead — truncation needs only file write
/// permission. The truncate opens through `regular_only` without creating: it
/// only runs while the name is still there, and a FIFO must not hang it. A
/// failure of the truncate or of its `sync_all` counts as the fallback failing;
/// the unlink's error is the one reported.
pub(super) fn erase_file(checkpoint_path: &Path) -> Leftovers {
    erase_at(&path_for(checkpoint_path))
}

fn erase_at(path: &Path) -> Leftovers {
    let erased = remove_name(path).or_else(|e| {
        tracing::warn!("wipe: commit-log removal failed ({e}); truncating to scrub");
        let scrub = regular_only(OpenOptions::new().write(true).truncate(true), path)
            .and_then(|f| f.sync_all());
        match scrub {
            Ok(()) => Ok(Removed::Gone),
            Err(trunc) => {
                tracing::warn!("wipe: commit-log truncation also failed: {trunc}");
                Err(e)
            }
        }
    });
    let mut left = Leftovers::default();
    left.note(path, erased);
    left
}

impl CommitLog {
    /// A handle that opens (and creates) the file on first append.
    pub fn open_lazy(checkpoint_path: &Path) -> Self {
        Self {
            path: path_for(checkpoint_path),
            file: None,
            generation: 0,
            suspended: false,
        }
    }

    /// Stage a batch that has WAL frames (read position: module doc).
    pub fn stage_under_wal(
        &self,
        lines: Vec<String>,
        _wal: &MutexGuard<'_, HistoryWal>,
    ) -> PendingLines {
        PendingLines {
            generation: self.generation,
            lines,
        }
    }

    /// Stage a batch with no WAL frame (read position: module doc).
    pub fn stage_unlearned(&self, lines: Vec<String>) -> PendingLines {
        PendingLines {
            generation: self.generation,
            lines,
        }
    }

    /// Append the staged lines unless a wipe intervened. An empty batch does
    /// not open (create) the file. One `write_all` per line (payload + newline
    /// in one buffer) so a line is never split even if the handle is shared;
    /// every line is attempted and the first error is returned.
    pub fn append(&mut self, pending: PendingLines) -> io::Result<Appended> {
        if pending.generation != self.generation {
            return Ok(Appended::Stale);
        }
        if self.suspended {
            return Ok(Appended::Suspended);
        }
        if pending.lines.is_empty() {
            return Ok(Appended::Written);
        }
        if self.file.is_none() {
            // Mirror HistoryWal::open_file: on a fresh install the first
            // logged event can precede any WAL append, so the parent
            // directory may not exist yet.
            ensure_parent_dir(&self.path)?;
            // Not through a link or a FIFO: the lines would land in the
            // link's target, or the append would block.
            self.file = Some(regular_only(
                OpenOptions::new().create(true).append(true),
                &self.path,
            )?);
        }
        let f = self.file.as_mut().expect("file set by preceding lines");
        let mut first_err: Option<io::Error> = None;
        for mut line in pending.lines {
            line.push('\n');
            if let Err(e) = f.write_all(line.as_bytes()) {
                first_err.get_or_insert(e);
            }
        }
        match first_err {
            None => Ok(Appended::Written),
            Some(e) => Err(e),
        }
    }

    /// Privacy wipe: bump the generation, drop the handle, and erase the file
    /// ([`erase_file`]) — all in the caller's one mutex section, so no append
    /// can fall between the bump and the unlink. The handle is dropped so a
    /// later append reopens (re-creates) the file instead of writing to an
    /// unlinked inode. The generation is bumped whatever the outcome.
    pub fn wipe(&mut self, _wal: &MutexGuard<'_, HistoryWal>) -> Leftovers {
        self.generation += 1;
        self.file = None;
        erase_at(&self.path)
    }

    /// Refuse or accept lines around a wipe (module doc). Reached only through
    /// [`super::wipe::suspend_appends`].
    pub(super) fn set_suspended(&mut self, suspended: bool) {
        self.suspended = suspended;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A real `HistoryWal` behind a `Mutex`, because `stage_under_wal` and
    /// `wipe` take the wal *guard* as their witness.
    struct Fx {
        _dir: tempfile::TempDir,
        cp: PathBuf,
        wal: Mutex<HistoryWal>,
    }

    fn fx() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let cp = dir.path().join("history.lxud");
        Fx {
            wal: Mutex::new(HistoryWal::new(&cp)),
            _dir: dir,
            cp,
        }
    }

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn lines_staged_before_a_wipe_are_dropped_and_no_file_appears() {
        for under_wal in [true, false] {
            let f = fx();
            let mut log = CommitLog::open_lazy(&f.cp);
            let wal = f.wal.lock().unwrap();
            let pending = if under_wal {
                log.stage_under_wal(lines(&["a"]), &wal)
            } else {
                log.stage_unlearned(lines(&["a"]))
            };
            log.wipe(&wal).into_result().unwrap();
            assert_eq!(log.append(pending).unwrap(), Appended::Stale);
            assert!(
                !path_for(&f.cp).exists(),
                "a stale append must not create the file"
            );
        }
    }

    #[test]
    fn lines_staged_after_a_wipe_are_written() {
        for under_wal in [true, false] {
            let f = fx();
            let mut log = CommitLog::open_lazy(&f.cp);
            let wal = f.wal.lock().unwrap();
            log.wipe(&wal).into_result().unwrap();
            let pending = if under_wal {
                log.stage_under_wal(lines(&["x", "y"]), &wal)
            } else {
                log.stage_unlearned(lines(&["x", "y"]))
            };
            assert_eq!(log.append(pending).unwrap(), Appended::Written);
            assert_eq!(std::fs::read_to_string(path_for(&f.cp)).unwrap(), "x\ny\n");
        }
    }

    #[test]
    fn suspended_lines_are_dropped_even_when_staged_after_the_wipe() {
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        log.set_suspended(true);
        let p = log.stage_unlearned(lines(&["during"]));
        assert_eq!(log.append(p).unwrap(), Appended::Suspended);
        assert!(!path_for(&f.cp).exists());
        log.set_suspended(false);
        let p = log.stage_unlearned(lines(&["after"]));
        assert_eq!(log.append(p).unwrap(), Appended::Written);
        assert_eq!(std::fs::read_to_string(path_for(&f.cp)).unwrap(), "after\n");
    }

    #[test]
    fn a_wipe_removes_what_was_written_before_it() {
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        let wal = f.wal.lock().unwrap();
        let p = log.stage_unlearned(lines(&["one", "two"]));
        assert_eq!(log.append(p).unwrap(), Appended::Written);
        assert!(path_for(&f.cp).exists());
        log.wipe(&wal).into_result().unwrap();
        assert!(!path_for(&f.cp).exists());
        // A later batch recreates the file with only its own line (the handle
        // was dropped, so it is not writing to the unlinked inode).
        let p = log.stage_unlearned(lines(&["three"]));
        assert_eq!(log.append(p).unwrap(), Appended::Written);
        assert_eq!(std::fs::read_to_string(path_for(&f.cp)).unwrap(), "three\n");
    }

    #[test]
    fn an_empty_batch_does_not_create_the_file() {
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        let p = log.stage_unlearned(Vec::new());
        assert_eq!(log.append(p).unwrap(), Appended::Written);
        assert!(!path_for(&f.cp).exists());
    }

    #[test]
    fn append_creates_a_missing_parent_dir() {
        let dir = tempfile::tempdir().unwrap();
        let cp = dir.path().join("nested").join("history.lxud");
        let mut log = CommitLog::open_lazy(&cp);
        let p = log.stage_unlearned(lines(&["a"]));
        assert_eq!(log.append(p).unwrap(), Appended::Written);
        assert!(path_for(&cp).exists());
    }

    /// A failed unlink falls back to truncation; the generation is bumped
    /// either way, so a batch staged before the wipe is still dropped (it
    /// must not land in the file the fallback just emptied).
    ///
    /// Not covered here: `sync_all` after the truncate, and its failure being
    /// the fallback's failure. There is no fault-injection point on the file,
    /// so a test cannot see it — it is carried by code review (the mutation
    /// "drop the sync_all" is undetectable by design).
    #[test]
    fn unlink_failure_falls_back_to_truncation_and_still_bumps() {
        use std::os::unix::fs::PermissionsExt;
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        let wal = f.wal.lock().unwrap();
        let p = log.stage_unlearned(lines(&["secret"]));
        assert_eq!(log.append(p).unwrap(), Appended::Written);
        let in_flight = log.stage_unlearned(lines(&["in-flight"]));

        let parent = f.cp.parent().unwrap().to_path_buf();
        let original = std::fs::metadata(&parent).unwrap().permissions();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        // Probe: root / CAP_DAC_OVERRIDE ignores directory permissions, so the
        // unlink would succeed there. Skip rather than assert a failure that
        // will not happen.
        if std::fs::write(parent.join("probe"), b"x").is_ok() {
            std::fs::set_permissions(&parent, original).unwrap();
            eprintln!("skipping: directory permissions are not enforced here");
            return;
        }
        let wiped = log.wipe(&wal).into_result();
        // Observe before restoring, then restore so the tempdir can be removed.
        let appended = log.append(in_flight);
        let len = std::fs::metadata(path_for(&f.cp)).map(|m| m.len());
        std::fs::set_permissions(&parent, original).unwrap();

        wiped.expect("the truncate fallback succeeds where the unlink cannot");
        assert_eq!(appended.unwrap(), Appended::Stale);
        assert_eq!(
            len.unwrap(),
            0,
            "the file was truncated, not left holding the line"
        );
    }

    /// A directory with something in it sits at the path, which the wipe does
    /// not delete: it reports that instead of claiming the log is gone, and
    /// still bumps.
    #[test]
    fn a_wipe_that_cannot_erase_the_log_reports_it() {
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        let wal = f.wal.lock().unwrap();
        std::fs::create_dir(path_for(&f.cp)).unwrap();
        std::fs::write(path_for(&f.cp).join("inside"), b"x").unwrap();
        let in_flight = log.stage_unlearned(lines(&["x"]));
        assert!(log.wipe(&wal).into_result().is_err());
        assert_eq!(log.append(in_flight).unwrap(), Appended::Stale);
    }

    fn mkfifo(path: &Path) {
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .expect("mkfifo");
        assert!(status.success());
    }

    // The FIFO cases below fail by hanging, not by a red assertion: an
    // unguarded open or `File::create` waits for a reader.

    #[test]
    fn a_symlinked_log_is_not_appended_through_and_the_wipe_unlinks_only_the_link() {
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        let target = f.cp.with_file_name("elsewhere.jsonl");
        std::fs::write(&target, b"keep\n").unwrap();
        std::os::unix::fs::symlink(&target, path_for(&f.cp)).unwrap();

        let p = log.stage_unlearned(lines(&["a"]));
        assert!(log.append(p).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"keep\n");

        let wal = f.wal.lock().unwrap();
        let err = log.wipe(&wal).into_result().unwrap_err();
        assert!(err.to_string().contains("commit-log.jsonl"), "{err}");
        assert!(std::fs::symlink_metadata(path_for(&f.cp)).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"keep\n");

        // The name is free again: the next line lands in a regular file.
        let p = log.stage_under_wal(lines(&["b"]), &wal);
        assert_eq!(log.append(p).unwrap(), Appended::Written);
        let meta = std::fs::symlink_metadata(path_for(&f.cp)).unwrap();
        assert!(meta.is_file());
        assert_eq!(std::fs::read(path_for(&f.cp)).unwrap(), b"b\n");
        assert_eq!(std::fs::read(&target).unwrap(), b"keep\n");
    }

    #[test]
    fn a_fifo_log_is_refused_by_append_and_removed_by_the_wipe() {
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        mkfifo(&path_for(&f.cp));

        let p = log.stage_unlearned(lines(&["a"]));
        assert!(log.append(p).is_err());

        let wal = f.wal.lock().unwrap();
        log.wipe(&wal).into_result().unwrap();
        assert!(std::fs::symlink_metadata(path_for(&f.cp)).is_err());
    }

    #[test]
    fn the_truncate_fallback_does_not_block_on_a_fifo() {
        use std::os::unix::fs::PermissionsExt;
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        let wal = f.wal.lock().unwrap();
        mkfifo(&path_for(&f.cp));

        let parent = f.cp.parent().unwrap().to_path_buf();
        let original = std::fs::metadata(&parent).unwrap().permissions();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        if std::fs::write(parent.join("probe"), b"x").is_ok() {
            std::fs::set_permissions(&parent, original).unwrap();
            eprintln!("skipping: directory permissions are not enforced here");
            return;
        }
        // The unlink is refused, so the fallback runs and must refuse the FIFO
        // rather than wait on it.
        let wiped = log.wipe(&wal).into_result();
        std::fs::set_permissions(&parent, original).unwrap();
        assert!(wiped.is_err());
    }
}
