use std::num::NonZeroU16;
use std::sync::Arc;

use super::*;
use crate::converter::testutil::{entry_with_id, zero_conn_with_fw};
use crate::converter::{convert, joined_surface};
use crate::dict::connection::ConnectionMatrix;
use crate::dict::{CompositeDictionary, DictError, Dictionary, TrieDictionary};

const POS: NonZeroU16 = NonZeroU16::new(7).unwrap();

fn layer(dict: &Arc<UserDictionary>) -> UserWordLayer {
    UserWordLayer::new(Arc::clone(dict), POS)
}

#[test]
fn register_and_lookup() {
    let dict = Arc::new(UserDictionary::new());
    assert!(dict.register("しゅうじ", "週次"));
    let entries = layer(&dict).lookup("しゅうじ");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].surface, "週次");
    assert_eq!(entries[0].cost, USER_COST);
    assert_eq!(entries[0].left_id, POS.get());
    assert_eq!(entries[0].right_id, POS.get());
}

#[test]
fn register_duplicate() {
    let dict = Arc::new(UserDictionary::new());
    assert!(dict.register("しゅうじ", "週次"));
    assert!(!dict.register("しゅうじ", "週次"));
    assert_eq!(layer(&dict).lookup("しゅうじ").len(), 1);
}

#[test]
fn register_multiple_surfaces() {
    let dict = Arc::new(UserDictionary::new());
    dict.register("しゅうじ", "週次");
    dict.register("しゅうじ", "修辞");
    let entries = layer(&dict).lookup("しゅうじ");
    assert_eq!(entries.len(), 2);
    let surfaces: Vec<&str> = entries.iter().map(|e| e.surface.as_str()).collect();
    assert!(surfaces.contains(&"週次"));
    assert!(surfaces.contains(&"修辞"));
}

#[test]
fn unregister() {
    let dict = Arc::new(UserDictionary::new());
    dict.register("しゅうじ", "週次");
    dict.register("しゅうじ", "修辞");
    assert!(dict.unregister("しゅうじ", "週次"));
    let entries = layer(&dict).lookup("しゅうじ");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].surface, "修辞");
}

#[test]
fn unregister_last_entry_removes_key() {
    let dict = Arc::new(UserDictionary::new());
    dict.register("しゅうじ", "週次");
    assert!(dict.unregister("しゅうじ", "週次"));
    assert!(layer(&dict).lookup("しゅうじ").is_empty());
    assert!(dict.list().is_empty());
}

#[test]
fn unregister_not_found() {
    let dict = UserDictionary::new();
    assert!(!dict.unregister("しゅうじ", "週次"));
}

#[test]
fn list_sorted() {
    let dict = UserDictionary::new();
    dict.register("みかん", "蜜柑");
    dict.register("あいう", "愛雨");
    dict.register("かき", "柿");
    let list = dict.list();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0], ("あいう".to_string(), "愛雨".to_string()));
    assert_eq!(list[1], ("かき".to_string(), "柿".to_string()));
    assert_eq!(list[2], ("みかん".to_string(), "蜜柑".to_string()));
}

#[test]
fn predict_by_prefix() {
    let dict = Arc::new(UserDictionary::new());
    dict.register("きょう", "今日");
    dict.register("きょうと", "京都");
    dict.register("かき", "柿");

    let results = layer(&dict).predict("きょう", 100);
    assert_eq!(results.len(), 2);
    let readings: Vec<&str> = results.iter().map(|r| r.reading.as_str()).collect();
    assert!(readings.contains(&"きょう"));
    assert!(readings.contains(&"きょうと"));
}

#[test]
fn predict_max_results() {
    let dict = Arc::new(UserDictionary::new());
    dict.register("きょう", "今日");
    dict.register("きょうと", "京都");
    let results = layer(&dict).predict("きょう", 1);
    assert_eq!(results.len(), 1);
}

#[test]
fn common_prefix_search_finds_prefixes() {
    let dict = Arc::new(UserDictionary::new());
    dict.register("き", "木");
    dict.register("きょう", "今日");
    dict.register("きょうと", "京都");

    let results = layer(&dict).common_prefix_search("きょうは");
    let readings: Vec<&str> = results.iter().map(|r| r.reading.as_str()).collect();
    assert!(readings.contains(&"き"));
    assert!(readings.contains(&"きょう"));
    // "きょうと" is NOT a prefix of "きょうは"
    assert!(!readings.contains(&"きょうと"));
}

#[test]
fn serialize_roundtrip() {
    let dict = UserDictionary::new();
    dict.register("しゅうじ", "週次");
    dict.register("かき", "柿");

    let bytes = dict.to_bytes().unwrap();
    let loaded = UserDictionary::from_bytes(&bytes).unwrap();

    assert_eq!(loaded.list(), dict.list());
    assert_eq!(loaded.list().len(), 2);
}

#[test]
fn file_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test_user_dict.lxuw");

    let dict = UserDictionary::new();
    dict.register("しゅうじ", "週次");
    dict.register("かき", "柿");
    dict.save(&path).unwrap();

    let loaded = UserDictionary::open(&path).unwrap();
    assert_eq!(loaded.list(), dict.list());
    assert_eq!(loaded.list().len(), 2);
}

#[test]
fn open_nonexistent_returns_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("does_not_exist.lxuw");
    let dict = UserDictionary::open(&path).unwrap();
    assert!(dict.list().is_empty());
}

#[test]
fn from_bytes_bad_magic() {
    let bytes = b"BADXsome data here";
    assert!(UserDictionary::from_bytes(bytes).is_err());
}

#[test]
fn from_bytes_too_short() {
    let bytes = b"LX";
    assert!(UserDictionary::from_bytes(bytes).is_err());
}

// --- Hardening: durable save + recovering open (design §9) ---

/// `.corrupt-*` quarantine files in `dir`.
fn corrupt_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(".corrupt-"))
        })
        .collect()
}

#[test]
fn open_recovering_quarantines_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user_dict.lxuw");
    let corrupt = b"BADX not a real lxuw file".to_vec();
    std::fs::write(&path, &corrupt).unwrap();

    let (dict, report) = UserDictionary::open_recovering(&path).unwrap();

    // Empty but usable; data loss surfaced.
    assert!(dict.list().is_empty());
    assert!(report.data_loss_suspected());
    assert_eq!(report.quarantined_paths.len(), 1);

    // Original path cleared; bytes preserved verbatim in the quarantine file.
    assert!(!path.exists());
    let quarantined = corrupt_files(dir.path());
    assert_eq!(quarantined.len(), 1);
    assert_eq!(std::fs::read(&quarantined[0]).unwrap(), corrupt);
}

#[test]
fn open_recovering_nonexistent_is_clean() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user_dict.lxuw");
    let (dict, report) = UserDictionary::open_recovering(&path).unwrap();
    assert!(dict.list().is_empty());
    assert!(!report.data_loss_suspected());
}

#[test]
fn open_recovering_valid_is_clean() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user_dict.lxuw");
    let dict = UserDictionary::new();
    dict.register("しゅうじ", "週次");
    dict.save(&path).unwrap();

    let (loaded, report) = UserDictionary::open_recovering(&path).unwrap();
    assert!(!report.data_loss_suspected());
    assert_eq!(
        loaded.list(),
        [("しゅうじ".to_string(), "週次".to_string())]
    );
    assert!(corrupt_files(dir.path()).is_empty());
}

#[test]
fn strict_open_corrupt_errors_without_side_effects() {
    // The CLI's strict open must NOT quarantine — an audit tool must never
    // rename a live user's file.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user_dict.lxuw");
    std::fs::write(&path, b"BADX corrupt").unwrap();

    assert!(UserDictionary::open(&path).is_err());
    assert!(path.exists()); // untouched, not renamed aside
    assert!(corrupt_files(dir.path()).is_empty());
}

#[test]
fn save_leaves_no_stray_tmp() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user_dict.lxuw");
    let dict = UserDictionary::new();
    dict.register("かき", "柿");
    dict.save(&path).unwrap();

    // The durable write removes its tmp via rename and never leaves a stray
    // sibling (the old `with_extension("tmp")` produced `user_dict.tmp`).
    let mut names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["user_dict.lxuw".to_string()]);
}

#[test]
fn from_bytes_rejects_oversized_length() {
    // Valid header + a bincode Vec length prefix claiming u64::MAX elements.
    // The allocation cap must reject it (fast Err), never attempt a giant
    // allocation.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(MAGIC);
    bytes.push(VERSION);
    bytes.extend_from_slice(&[0xFF; 8]);
    assert!(UserDictionary::from_bytes(&bytes).is_err());
}

#[test]
fn open_recovering_rotates_quarantine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user_dict.lxuw");
    // Each corrupt open quarantines then rotates; only the newest are kept.
    for _ in 0..(QUARANTINE_KEEP + 1) {
        std::fs::write(&path, b"BADX corrupt").unwrap();
        let (_dict, report) = UserDictionary::open_recovering(&path).unwrap();
        assert!(report.data_loss_suspected());
    }
    assert_eq!(corrupt_files(dir.path()).len(), QUARANTINE_KEEP);
}

fn system() -> TrieDictionary {
    TrieDictionary::from_entries([("かき".to_string(), vec![entry_with_id("柿", 3000, 1)])])
}

#[test]
fn user_words_without_a_pos_id_is_an_error() {
    let words = Arc::new(UserDictionary::new());
    let err = CompositeDictionary::with_user_words(system(), words, None)
        .err()
        .unwrap();
    assert!(matches!(err, DictError::MissingUserPosId), "{err}");
}

#[test]
fn user_words_pos_id_outside_the_matrix_is_an_error() {
    let words = Arc::new(UserDictionary::new());
    let err = CompositeDictionary::with_user_words(
        system().with_user_pos_id(POS),
        words,
        Some(&zero_conn_with_fw(POS.get(), 0, 0)),
    )
    .err()
    .unwrap();
    assert!(
        matches!(err, DictError::UserPosIdOutOfRange { id: 7, num_ids: 7 }),
        "{err}"
    );
}

#[test]
fn user_words_take_the_system_pos_id_and_stay_shared() {
    let words = Arc::new(UserDictionary::new());
    let dict = CompositeDictionary::with_user_words(
        system().with_user_pos_id(POS),
        Arc::clone(&words),
        Some(&zero_conn_with_fw(POS.get() + 1, 0, 0)),
    )
    .unwrap();
    assert!(dict.lookup("しゅうじ").is_empty());

    words.register("しゅうじ", "週次");
    let entries = dict.lookup("しゅうじ");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (entries[0].left_id, entries[0].right_id, entries[0].cost),
        (POS.get(), POS.get(), USER_COST)
    );

    words.unregister("しゅうじ", "週次");
    assert!(dict.lookup("しゅうじ").is_empty());
}

/// The ranking the cost and the POS id are for: a user word beats a homophone
/// of its POS that costs more, and loses it under an id with a costly
/// connection (the drift of #407).
#[test]
fn user_word_beats_a_homophone_under_its_own_pos_id() {
    const COSTLY: u16 = POS.get() + 1;
    let n = usize::from(COSTLY) + 1;
    // Row 0 is BOS: only the transition into COSTLY has a cost.
    let mut costs = vec!["0"; n * n];
    costs[usize::from(COSTLY)] = "3777";
    let conn = ConnectionMatrix::from_text(&format!("{n} {n}\n{}", costs.join("\n"))).unwrap();
    let top = |pos_id: u16| {
        let homophone = entry_with_id("習字", USER_COST + 1, POS.get());
        let system = TrieDictionary::from_entries([("しゅうじ".to_string(), vec![homophone])])
            .with_user_pos_id(NonZeroU16::new(pos_id).unwrap());
        let words = Arc::new(UserDictionary::new());
        words.register("しゅうじ", "週次");
        let dict = CompositeDictionary::with_user_words(system, words, Some(&conn)).unwrap();
        joined_surface(&convert(&dict, Some(&conn), "しゅうじ"))
    };
    assert_eq!(top(POS.get()), "週次");
    assert_eq!(top(COSTLY), "習字");
}

/// A user word equal to a system word keeps one entry, the user's, ahead of
/// the other words of the reading.
#[test]
fn user_word_replaces_the_equal_system_word() {
    let words = Arc::new(UserDictionary::new());
    words.register("かき", "柿");
    words.register("かき", "牡蠣");
    let dict =
        CompositeDictionary::with_user_words(system().with_user_pos_id(POS), words, None).unwrap();
    let got: Vec<(String, i16, u16)> = dict
        .lookup("かき")
        .into_iter()
        .map(|e| (e.surface, e.cost, e.left_id))
        .collect();
    assert_eq!(
        got,
        [
            ("柿".to_string(), USER_COST, POS.get()),
            ("牡蠣".to_string(), USER_COST, POS.get()),
        ]
    );
}
