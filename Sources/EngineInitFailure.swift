import Foundation

/// A non-recoverable or degraded condition detected during engine startup.
/// Recorded for visibility only — fallback behavior is unchanged.
enum EngineInitFailure {
    /// System dictionary failed to load. Fatal: the engine cannot start.
    case dictionary(detail: String)
    /// User dictionary file could not be opened (entries unavailable).
    /// Environmental read failures only (e.g. permissions) — corruption no
    /// longer throws (it quarantines; see `.userDictionaryDataLoss`).
    case userDictionary(detail: String)
    /// User dictionary recovery quarantined a corrupt file: registration keeps
    /// working (empty dictionary), but the previously registered words were
    /// lost (bytes preserved in `.corrupt-*` when the rename succeeded).
    case userDictionaryDataLoss(detail: String)
    /// Composite (system + user) dictionary creation failed;
    /// user dictionary entries are not reflected in conversion.
    case compositeDictionary(detail: String)
    /// User history could not be opened (learning disabled). Environmental
    /// read failures only (e.g. permissions) — corruption no longer throws.
    case history(detail: String)
    /// User history recovery quarantined corrupt data: learning is running,
    /// but some past learning was lost (bytes preserved in `.corrupt-*`).
    case historyDataLoss(detail: String)
    /// A deletion requested in an earlier session never reached disk, so the
    /// history loaded at startup may still hold the entry it was meant to
    /// remove (#312). The inverse of `.historyDataLoss`: here data survived
    /// that should not have.
    ///
    /// An init failure rather than a `LexHistoryDurabilityIssue` on lifetime.
    /// Runtime issues are polled because the *disk* retracts them — a frozen
    /// WAL thaws, an unpersisted deletion is covered by the next checkpoint.
    /// No amount of the disk recovering retracts this one: the deletion is
    /// already lost, and only the user deleting again resolves it. Two user
    /// actions do retire the row — acknowledging it, and wiping the history,
    /// which makes the claim false rather than stale — and both go through
    /// `EngineControlService.retractRowIfSettled()`.
    case historyDeletionLost(detail: String)
    /// A full wipe from an earlier session stopped partway and this startup
    /// could not finish it: files holding input the user asked to erase may
    /// still be on disk (or only the record that it finished could not be
    /// saved; `detail` says which). Nothing retries it before the next start, so it latches;
    /// wiping again with success retires it.
    case historyWipeIncomplete(detail: String)
    /// Custom settings.toml exists but failed to parse (defaults in effect).
    case customSettings(detail: String)
    /// Custom romaji.toml exists but could not be used (the embedded table is
    /// in effect).
    case customRomaji(detail: String)
}
