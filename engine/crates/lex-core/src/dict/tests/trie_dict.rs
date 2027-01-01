use crate::dict::{DictEntry, DictError, Dictionary, TrieDictionary};

fn sample_dict() -> TrieDictionary {
    let entries = vec![
        (
            "かん".to_string(),
            vec![
                DictEntry {
                    surface: "缶".to_string(),
                    cost: 5000,
                    left_id: 0,
                    right_id: 0,
                    symbol: false,
                },
                DictEntry {
                    surface: "管".to_string(),
                    cost: 5200,
                    left_id: 0,
                    right_id: 0,
                    symbol: false,
                },
            ],
        ),
        (
            "かんじ".to_string(),
            vec![
                DictEntry {
                    surface: "漢字".to_string(),
                    cost: 5100,
                    left_id: 0,
                    right_id: 0,
                    symbol: false,
                },
                DictEntry {
                    surface: "感じ".to_string(),
                    cost: 5150,
                    left_id: 0,
                    right_id: 0,
                    symbol: false,
                },
                DictEntry {
                    surface: "幹事".to_string(),
                    cost: 5300,
                    left_id: 0,
                    right_id: 0,
                    symbol: false,
                },
            ],
        ),
        (
            "かんじょう".to_string(),
            vec![
                DictEntry {
                    surface: "感情".to_string(),
                    cost: 5000,
                    left_id: 0,
                    right_id: 0,
                    symbol: false,
                },
                DictEntry {
                    surface: "勘定".to_string(),
                    cost: 5400,
                    left_id: 0,
                    right_id: 0,
                    symbol: false,
                },
            ],
        ),
        (
            "き".to_string(),
            vec![DictEntry {
                surface: "木".to_string(),
                cost: 4000,
                left_id: 0,
                right_id: 0,
                symbol: false,
            }],
        ),
    ];
    TrieDictionary::from_entries(entries)
}

#[test]
fn test_lookup_exact() {
    let dict = sample_dict();
    let results = dict.lookup("かんじ");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].surface, "漢字");
    assert_eq!(results[1].surface, "感じ");
    assert_eq!(results[2].surface, "幹事");
}

#[test]
fn test_lookup_not_found() {
    let dict = sample_dict();
    assert!(dict.lookup("そんざい").is_empty());
}

#[test]
fn test_predict() {
    let dict = sample_dict();
    let results = dict.predict("かん", 100);
    assert_eq!(results.len(), 3); // かん, かんじ, かんじょう
    let readings: Vec<&str> = results.iter().map(|r| r.reading.as_str()).collect();
    assert!(readings.contains(&"かん"));
    assert!(readings.contains(&"かんじ"));
    assert!(readings.contains(&"かんじょう"));
}

#[test]
fn test_predict_max_results() {
    let dict = sample_dict();
    let results = dict.predict("かん", 2);
    assert_eq!(results.len(), 2);
}

#[test]
fn test_predict_max_results_zero() {
    let dict = sample_dict();
    let results = dict.predict("かん", 0);
    assert!(results.is_empty());
}

#[test]
fn test_predict_no_match() {
    let dict = sample_dict();
    let results = dict.predict("そ", 100);
    assert!(results.is_empty());
}

#[test]
fn test_cost_ordering() {
    let dict = sample_dict();
    let results = dict.lookup("かんじ");
    for w in results.windows(2) {
        assert!(w[0].cost <= w[1].cost, "entries should be sorted by cost");
    }
}

#[test]
fn test_serialize_roundtrip() {
    let dict = sample_dict();
    let bytes = dict.to_bytes().unwrap();
    let dict2 = TrieDictionary::from_bytes(&bytes).unwrap();

    let r1 = dict.lookup("かんじ");
    let r2 = dict2.lookup("かんじ");
    assert_eq!(r1.len(), r2.len());
    for (a, b) in r1.iter().zip(r2.iter()) {
        assert_eq!(a.surface, b.surface);
        assert_eq!(a.cost, b.cost);
    }
}

#[test]
fn test_invalid_magic() {
    let result = TrieDictionary::from_bytes(b"XXXX\x02data");
    assert!(matches!(result, Err(DictError::InvalidMagic)));
}

#[test]
fn test_header_too_short() {
    let result = TrieDictionary::from_bytes(b"LXD");
    assert!(matches!(result, Err(DictError::InvalidHeader)));
}

#[test]
fn test_unsupported_version() {
    let result = TrieDictionary::from_bytes(b"LXDX\x99");
    assert!(matches!(result, Err(DictError::UnsupportedVersion(0x99))));
}

fn flagged_dict() -> TrieDictionary {
    TrieDictionary::from_entries(vec![(
        "ぱい".to_string(),
        vec![
            DictEntry {
                surface: "パイ".to_string(),
                cost: 3000,
                left_id: 7,
                right_id: 8,
                symbol: false,
            },
            DictEntry {
                surface: "Π".to_string(),
                cost: 0,
                left_id: 9,
                right_id: 9,
                symbol: true,
            },
        ],
    )])
}

fn flags(dict: &TrieDictionary) -> Vec<(String, i16, u16, u16, bool)> {
    dict.lookup("ぱい")
        .into_iter()
        .map(|e| (e.surface, e.cost, e.left_id, e.right_id, e.symbol))
        .collect()
}

/// v5 stores the symbol flag per entry; both the owned and the mmap reader
/// return it with the other fields intact.
#[test]
fn test_symbol_flag_roundtrip_v5() {
    let dict = flagged_dict();
    let expected = vec![
        ("パイ".to_string(), 3000, 7, 8, false),
        ("Π".to_string(), 0, 9, 9, true),
    ];
    assert_eq!(flags(&dict), expected);

    let bytes = dict.to_bytes().unwrap();
    assert_eq!(bytes[4], 5, "lexime.dict version");
    assert_eq!(
        flags(&TrieDictionary::from_bytes(&bytes).unwrap()),
        expected
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v5.dict");
    dict.save(&path).unwrap();
    assert_eq!(flags(&TrieDictionary::open(&path).unwrap()), expected);
}

/// A v4 file (12-byte entries, no flag) is refused, not misread (fail closed).
#[test]
fn test_v4_dict_rejected() {
    let mut bytes = flagged_dict().to_bytes().unwrap();
    bytes[4] = 4;
    assert!(matches!(
        TrieDictionary::from_bytes(&bytes),
        Err(DictError::UnsupportedVersion(4))
    ));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v4.dict");
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        TrieDictionary::open(&path),
        Err(DictError::UnsupportedVersion(4))
    ));
}

#[test]
fn test_embedded_trie_error_preserved() {
    // Failures from the embedded `lexime_trie` loader must bubble up
    // through `DictError::Trie(_)` with the original `TrieError`
    // variant (and payload) intact, not flattened onto `InvalidHeader`
    // / `UnsupportedVersion(0)` / `Parse(_)` as in the pre-0.5 mapping.
    //
    // Construct a valid LXDX outer frame with `trie_len = 24` pointing
    // at an LXTR header that declares version 99. `DictError::Trie`
    // must carry `TrieError::InvalidVersion(99)`.
    use lexime_trie::TrieError;

    let mut bytes = Vec::with_capacity(48);
    bytes.extend_from_slice(b"LXDX");
    bytes.push(5); // LXDX VERSION
    bytes.extend_from_slice(&[0, 0, 0]); // reserved
    bytes.extend_from_slice(&24u32.to_ne_bytes()); // trie_len
    bytes.extend_from_slice(&0u32.to_ne_bytes()); // pool_len
    bytes.extend_from_slice(&0u32.to_ne_bytes()); // entries_len
    bytes.extend_from_slice(&0u32.to_ne_bytes()); // reading_count

    bytes.extend_from_slice(b"LXTR");
    bytes.push(99); // bogus LXTR version
    bytes.extend_from_slice(&[0u8; 19]); // rest of LXTR 24-byte header

    match TrieDictionary::from_bytes(&bytes) {
        Err(DictError::Trie(TrieError::InvalidVersion(99))) => {}
        Err(DictError::Trie(other)) => panic!("expected InvalidVersion(99), got Trie({other:?})"),
        Err(other) => panic!("expected DictError::Trie, got {other:?}"),
        Ok(_) => panic!("expected error on corrupt embedded trie"),
    }
}

#[test]
fn test_predict_ranked_cost_order() {
    let dict = sample_dict();
    let results = dict.predict_ranked("かん", 100, 200, &|_, _| false);
    // Should be sorted by cost ascending
    for w in results.windows(2) {
        assert!(
            w[0].1.cost <= w[1].1.cost,
            "predict_ranked should be cost-ordered: {} <= {}",
            w[0].1.cost,
            w[1].1.cost,
        );
    }
}

#[test]
fn test_predict_ranked_dedup_surface() {
    // Create a dict where two different readings produce the same surface
    let entries = vec![
        (
            "かん".to_string(),
            vec![DictEntry {
                surface: "感".to_string(),
                cost: 5200,
                left_id: 0,
                right_id: 0,
                symbol: false,
            }],
        ),
        (
            "かんじ".to_string(),
            vec![DictEntry {
                surface: "感".to_string(),
                cost: 5000,
                left_id: 0,
                right_id: 0,
                symbol: false,
            }],
        ),
    ];
    let dict = TrieDictionary::from_entries(entries);
    let results = dict.predict_ranked("かん", 100, 200, &|_, _| false);
    // "感" should appear only once, with the lower cost (5000)
    let surfaces: Vec<&str> = results.iter().map(|(_, e)| e.surface.as_str()).collect();
    assert_eq!(
        surfaces.iter().filter(|&&s| s == "感").count(),
        1,
        "duplicate surface should be deduplicated"
    );
    let entry = results.iter().find(|(_, e)| e.surface == "感").unwrap();
    assert_eq!(entry.1.cost, 5000, "should keep lowest cost");
}

#[test]
fn test_predict_ranked_max_results() {
    let dict = sample_dict();
    let results = dict.predict_ranked("かん", 2, 200, &|_, _| false);
    assert_eq!(results.len(), 2);
}

#[test]
fn test_predict_ranked_no_match() {
    let dict = sample_dict();
    let results = dict.predict_ranked("そ", 100, 200, &|_, _| false);
    assert!(results.is_empty());
}

#[test]
fn test_open_mmap() {
    let dict = sample_dict();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.dict");
    dict.save(&path).unwrap();

    let dict2 = TrieDictionary::open(&path).unwrap();
    let r1 = dict.lookup("かんじ");
    let r2 = dict2.lookup("かんじ");
    assert_eq!(r1.len(), r2.len());
    for (a, b) in r1.iter().zip(r2.iter()) {
        assert_eq!(a.surface, b.surface);
        assert_eq!(a.cost, b.cost);
    }

    // Verify predictive search also works with mmap-backed trie
    let p1 = dict.predict("かん", 100);
    let p2 = dict2.predict("かん", 100);
    assert_eq!(p1.len(), p2.len());
}

/// The user-word POS id is stored in the header; all-zero means none, and the
/// format stays version 5.
#[test]
fn test_user_pos_id_roundtrip() {
    let none = sample_dict().to_bytes().unwrap();
    assert_eq!((none[4], &none[5..8]), (5, &[0, 0, 0][..]));
    assert_eq!(
        TrieDictionary::from_bytes(&none).unwrap().user_pos_id(),
        None
    );

    let id = std::num::NonZeroU16::new(1234).unwrap();
    let dict = sample_dict().with_user_pos_id(id);
    let bytes = dict.to_bytes().unwrap();
    assert_eq!((bytes[4], bytes[7]), (5, 0));
    assert_eq!(
        TrieDictionary::from_bytes(&bytes).unwrap().user_pos_id(),
        Some(id)
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pos.dict");
    dict.save(&path).unwrap();
    assert_eq!(TrieDictionary::open(&path).unwrap().user_pos_id(), Some(id));
}
