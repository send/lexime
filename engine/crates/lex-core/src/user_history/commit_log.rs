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
//! **Lock order: wal -> commit_log (one way).** `CommitLog` is plain file I/O
//! behind a caller-owned `Mutex`; none of its methods takes the wal lock. The
//! wal guard parameters are *witnesses* (as in `deletion_gen_under_wal_lock`)
//! that the caller already holds it, not something taken here.
//!
//! Read positions (§3-A of the plan): a batch with a WAL frame reads the
//! generation under the wal lock ([`CommitLog::stage_under_wal`]) so its
//! learning and its log lines share one linearization point with `clear`
//! (which holds the wal lock from before its commit point); a batch with no
//! frame (`learn == false` only) never takes the wal lock and reads the
//! generation when it has assembled its lines ([`CommitLog::stage_unlearned`]).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

use crate::persist::ensure_parent_dir;
use crate::user_history::wal::HistoryWal;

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
}

/// Lines decided in one batch plus the generation they were decided in.
/// Constructed only by [`CommitLog::stage_under_wal`] / [`stage_unlearned`]
/// (`CommitLog::stage_unlearned`); consumed by [`CommitLog::append`].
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
}

impl CommitLog {
    /// A handle that opens (and creates) the file on first append.
    pub fn open_lazy(checkpoint_path: &Path) -> Self {
        Self {
            path: path_for(checkpoint_path),
            file: None,
            generation: 0,
        }
    }

    /// Stage a batch that has WAL frames. The generation is read while the
    /// caller holds the wal lock (the guard is the witness): `clear` holds it
    /// from before its commit point until after its wipe, so a batch staged
    /// here is ordered against `clear` exactly as its learning is.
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

    /// Stage a batch with no WAL frame (nothing to order against `clear`'s
    /// wal-held section, and it must not take the wal lock). The generation
    /// is read now, after the lines were assembled.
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
        if pending.lines.is_empty() {
            return Ok(Appended::Written);
        }
        if self.file.is_none() {
            // Mirror HistoryWal::open_file: on a fresh install the first
            // logged event can precede any WAL append, so the parent
            // directory may not exist yet.
            ensure_parent_dir(&self.path)?;
            self.file = Some(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)?,
            );
        }
        let f = self.file.as_mut().expect("file set by preceding lines");
        let mut first_err: Option<io::Error> = None;
        for line in &pending.lines {
            let mut buf = Vec::with_capacity(line.len() + 1);
            buf.extend_from_slice(line.as_bytes());
            buf.push(b'\n');
            if let Err(e) = f.write_all(&buf) {
                first_err.get_or_insert(e);
            }
        }
        match first_err {
            None => Ok(Appended::Written),
            Some(e) => Err(e),
        }
    }

    /// Privacy wipe: bump the generation, drop the handle, and remove the
    /// file — all in the caller's one mutex section, so no append can fall
    /// between the bump and the unlink. The handle is dropped so a later
    /// append reopens (re-creates) the file instead of writing to an unlinked
    /// inode.
    ///
    /// If the unlink fails (an external reader, an unwritable parent dir) the
    /// file is truncated and synced instead — truncation needs only file
    /// write permission, and the commit log has no startup scrub backstop
    /// (recovery never touches it). A failure of the truncate or of its
    /// `sync_all` counts as the fallback failing; the unlink's error is
    /// returned. The generation is bumped regardless of the outcome.
    pub fn wipe(&mut self, _wal: &MutexGuard<'_, HistoryWal>) -> io::Result<()> {
        self.generation += 1;
        self.file = None;
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => {
                tracing::warn!("clear: commit-log removal failed ({e}); truncating to scrub");
                match File::create(&self.path).and_then(|f| f.sync_all()) {
                    Ok(()) => Ok(()),
                    Err(trunc) => {
                        tracing::warn!("clear: commit-log truncation also failed: {trunc}");
                        Err(e)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::user_history::recovery::open_recovering;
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
        let (_h, wal, _r) = open_recovering(&cp, 1000).unwrap();
        Fx {
            _dir: dir,
            cp,
            wal: Mutex::new(wal),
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
            log.wipe(&wal).unwrap();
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
            log.wipe(&wal).unwrap();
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
    fn a_wipe_removes_what_was_written_before_it() {
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        let wal = f.wal.lock().unwrap();
        let p = log.stage_unlearned(lines(&["one", "two"]));
        assert_eq!(log.append(p).unwrap(), Appended::Written);
        assert!(path_for(&f.cp).exists());
        log.wipe(&wal).unwrap();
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
    ///
    /// Not root: root ignores the `0o500` that makes the unlink fail.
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
        let wiped = log.wipe(&wal);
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

    /// Unlink and truncate both fail (a directory sits at the path: `unlink`
    /// refuses it and `File::create` cannot open it): the wipe reports the
    /// failure instead of claiming the log is gone, and still bumps.
    #[test]
    fn a_wipe_that_cannot_unlink_or_truncate_reports_the_error() {
        let f = fx();
        let mut log = CommitLog::open_lazy(&f.cp);
        let wal = f.wal.lock().unwrap();
        std::fs::create_dir(path_for(&f.cp)).unwrap();
        let in_flight = log.stage_unlearned(lines(&["x"]));
        assert!(log.wipe(&wal).is_err());
        assert_eq!(log.append(in_flight).unwrap(), Appended::Stale);
    }
}
