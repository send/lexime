//! The physical half of a full wipe (`clear`), shared by the engine's `clear`,
//! by the start that finishes an interrupted one, and by the wipe of a history
//! that could not be opened ([`erase_unopened`]).
//!
//! A wipe commits by saving an empty checkpoint, and only then erases the files
//! that still hold the erased input: the commit log, the recovery artifacts and
//! the WAL. The checkpoint therefore carries a mark, `wipe_pending`, from the
//! commit until all of that is gone. The protocol:
//!
//! 1. save the empty checkpoint **with** the mark — the commit point
//!    ([`commit`]);
//! 2. suspend WAL and commit-log appends ([`suspend_appends`]);
//! 3. erase the files ([`erase_rest`]);
//! 4. save the current state **without** the mark, then drop it from memory
//!    ([`settle`]), then resume appends.
//!
//! **Invariant:** while the checkpoint on disk carries the mark, those files
//! hold only what predates the wipe. That is what lets a start that finds the
//! mark erase them without looking inside, and why appends stop: anything
//! learned meanwhile lives in memory and in the (still marked) checkpoint.
//! Without the mark nothing is ever erased on a guess.
//!
//! An unfinished wipe is retried by the next start or by another `clear`, and
//! by nothing in between: a retry per commit would put a directory sweep and an
//! fsync in front of the key thread.

use std::io;
use std::path::{Path, PathBuf};

use tracing::warn;

use crate::persist::{self, AtomicWrite, Removed};

use super::commit_log::{self, CommitLog};
use super::deletion_marker;
use super::recovery::remove_recovery_artifacts;
use super::wal::HistoryWal;
use super::UserHistory;

/// What a wipe could not erase, by why — the reason decides whether trying
/// again can help.
#[derive(Debug, Default)]
#[must_use = "what a wipe left behind must be reported"]
pub struct Leftovers {
    /// Names that could not be removed.
    failed: Vec<String>,
    first_err: Option<io::Error>,
    /// Names whose bytes are not ours to remove: a link's target, a directory
    /// with something in it. Each says which.
    not_ours: Vec<String>,
    /// The directory could not be listed (in full), so more may be there.
    listing: Option<(PathBuf, io::Error)>,
}

impl Leftovers {
    pub(crate) fn note(&mut self, path: &Path, outcome: io::Result<Removed>) {
        let name = persist::file_label(path);
        match outcome {
            Ok(Removed::Gone) => {}
            Ok(Removed::Link) => self.not_ours.push(format!("{name} (link target kept)")),
            Ok(Removed::OccupiedDir) => self.not_ours.push(format!("{name} (non-empty directory)")),
            Err(e) => {
                self.failed.push(name);
                self.first_err.get_or_insert(e);
            }
        }
    }

    pub(super) fn note_listing(&mut self, dir: &Path, err: Option<io::Error>) {
        if let Some(e) = err {
            self.listing.get_or_insert((dir.to_path_buf(), e));
        }
    }

    fn merge(&mut self, other: Self) {
        self.failed.extend(other.failed);
        self.not_ours.extend(other.not_ours);
        self.first_err = self.first_err.take().or(other.first_err);
        self.listing = self.listing.take().or(other.listing);
    }

    /// Whether erasing again could get further. A link's target and somebody's
    /// directory will still be there next time; holding the wipe open for them
    /// would suspend appends forever.
    fn retry_may_help(&self) -> bool {
        !self.failed.is_empty() || self.listing.is_some()
    }

    /// What is left, by name. File names are fixed patterns, never user text.
    fn describe(&self) -> Option<String> {
        let names: Vec<&str> = self
            .failed
            .iter()
            .chain(&self.not_ours)
            .map(String::as_str)
            .collect();
        let mut parts = Vec::new();
        if !names.is_empty() {
            let mut part = format!("{} file(s) remain: {}", names.len(), names.join(", "));
            if let Some(e) = &self.first_err {
                part.push_str(&format!(" (first error: {e})"));
            }
            parts.push(part);
        }
        if let Some((dir, e)) = &self.listing {
            parts.push(format!(
                "listing {} failed ({e}); other files may remain",
                dir.display()
            ));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// `Err` naming what is left.
    #[cfg(test)]
    pub(super) fn into_result(self) -> io::Result<()> {
        self.describe()
            .map_or(Ok(()), |msg| Err(io::Error::other(msg)))
    }
}

/// Where a wipe stands after [`settle`].
#[derive(Clone, Debug)]
pub struct WipeOutcome {
    /// The checkpoint on disk no longer carries the mark. Only then may the
    /// caller drop it from memory.
    pub finished: bool,
    /// Whether WAL and commit-log appends must stay off for this process's
    /// life. Not the negation of `finished`: see [`settle`].
    pub appends_suspended: bool,
    /// What is still on disk, or why the wipe could not be recorded as done.
    /// `None` when everything was erased.
    pub problem: Option<String>,
}

/// Stop (or resume) writing learning to disk anywhere but the checkpoint, for
/// as long as a wipe is unfinished. The only way to do either from outside this
/// module: the next start of an unfinished wipe erases both files unread, so
/// suspending one of them alone would lose what the other went on recording.
pub fn suspend_appends(wal: &mut HistoryWal, commit_log: &mut CommitLog, suspended: bool) {
    wal.set_suspended(suspended);
    commit_log.set_suspended(suspended);
}

/// The commit point: save `empty` (from [`UserHistory::wiped`]) over the
/// checkpoint. `Err` means nothing changed.
///
/// The save replaces a link at that name, and what the link led to keeps the
/// old history. That is among the leftovers, like any other link's target.
pub fn commit(checkpoint_path: &Path, empty: &UserHistory) -> io::Result<Leftovers> {
    let was_link = std::fs::symlink_metadata(checkpoint_path).is_ok_and(|m| m.is_symlink());
    empty.save(checkpoint_path)?;
    let mut left = Leftovers::default();
    if was_link {
        left.note(checkpoint_path, Ok(Removed::Link));
    }
    Ok(left)
}

/// Erase every wipe target except the checkpoint. `so_far` is what the
/// [`commit`] left. `commit_log` is the outcome
/// of erasing the commit log, which comes first and which a live engine must do
/// under that log's own lock; taking it as an argument keeps it from being
/// forgotten.
///
/// Every step runs whatever the earlier ones did: each file holds user text and
/// they are independent of each other. The WAL goes last because it is the one
/// target an older build's start would scrub as well (not after
/// [`erase_unopened`], which cannot name a seq that covers it).
///
/// The directory is fsynced at the end even when something is left, and only
/// logged on failure: an unlink that rolls back after a crash puts the erased
/// input back, but a failed fsync cannot be retried into success.
pub fn erase_rest(wal: &mut HistoryWal, so_far: Leftovers, commit_log: Leftovers) -> Leftovers {
    let mut left = so_far;
    left.merge(commit_log);
    left.merge(remove_recovery_artifacts(wal.checkpoint_path()));
    let erased = wal.erase();
    left.note(wal.wal_path(), erased);
    if !persist::sync_parent_dir(wal.checkpoint_path()) {
        warn!("wipe: directory sync failed; unlinks may not be durable");
    }
    left
}

/// Record the wipe as finished if it is: save `unmarked` (the current state
/// without the mark) over the marked checkpoint. The mark stays, and appends
/// stay off, when another attempt could still erase something or the save fails.
///
/// A save whose directory entry was not flushed counts as finished, but leaves
/// appends off: power loss could bring the marked checkpoint's name back, and
/// the start that found it would erase what had been appended since.
pub fn settle(
    checkpoint_path: &Path,
    left: Leftovers,
    unmarked: impl FnOnce() -> io::Result<Vec<u8>>,
) -> WipeOutcome {
    let problem = left.describe();
    let pending = |problem| WipeOutcome {
        finished: false,
        appends_suspended: true,
        problem,
    };
    if left.retry_may_help() {
        return pending(problem);
    }
    let saved = unmarked().and_then(|bytes| {
        persist::write_atomic_staged(checkpoint_path, &bytes).map_err(|e| e.into_io())
    });
    match saved {
        Ok(name) => {
            let unconfirmed = matches!(name, AtomicWrite::NameUnconfirmed);
            if unconfirmed {
                warn!("wipe finished, but its record may not survive power loss; appends stay off");
            }
            WipeOutcome {
                finished: true,
                appends_suspended: unconfirmed,
                problem,
            }
        }
        Err(e) => {
            let save = format!("recording the wipe as finished failed: {e}");
            pending(Some(match problem {
                Some(p) => format!("{p}; {save}"),
                None => save,
            }))
        }
    }
}

/// Wipe a history nobody has open, from its path alone: the one that could not
/// be read at startup (#433). Nothing here needs reading it: the checkpoint is
/// replaced by name and the rest is unlinked.
///
/// `Err` means the commit point was not reached and nothing changed. The caller
/// must know that this process has no `HistoryWal` or `CommitLog` on the path;
/// that no other process does is the standing one-writer-per-path assumption.
pub fn erase_unopened(checkpoint_path: &Path) -> io::Result<WipeOutcome> {
    // The highest seq in the WAL is unknown, and 0 is fine: while the mark
    // stands the WAL is not read, and the mark goes only after the WAL has. A
    // build that does not know the mark would replay it, though, if the user
    // went back to one before the next start finished the wipe (SPEC §保存).
    let empty = UserHistory::wiped(0);
    let replaced = commit(checkpoint_path, &empty)?;
    // Before the mark goes: an `Unflushed` left behind would outrank seq 0 at
    // the next start and report a deletion this wipe made moot. It holds no
    // user text, so a failure does not hold the wipe open.
    if !deletion_marker::remove(checkpoint_path) {
        warn!("wipe: the deletion marker could not be removed; the next start may report it");
    }
    let mut wal = HistoryWal::new(checkpoint_path);
    let left = erase_rest(&mut wal, replaced, commit_log::erase_file(checkpoint_path));
    Ok(settle(checkpoint_path, left, || {
        empty.to_bytes_wipe_finished()
    }))
}
