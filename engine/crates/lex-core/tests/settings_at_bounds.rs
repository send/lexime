//! Every bounded knob at its bound at once: the cost arithmetic must hold it,
//! with a history (the larger N-best population) and without. Test builds
//! panic on overflow, so running the pipeline is the check. Its own process,
//! as settings are per process.

use lex_core::candidates::generate_candidates;
use lex_core::converter::tune::FeatureWeights;
use lex_core::converter::ConversionContext;
use lex_core::dict::connection::ConnectionMatrix;
use lex_core::dict::{DictEntry, TrieDictionary};
use lex_core::settings::{default_toml, init_custom, settings, MAX_COST_KNOB, MAX_NBEST};
use lex_core::user_history::UserHistory;

const NOW: u64 = 4_000_000_000;

#[test]
fn conversion_holds_every_knob_at_its_bound() {
    let bounded = [
        "segment_penalty",
        "mixed_script_bonus",
        "katakana_penalty",
        "pure_kanji_bonus",
        "latin_penalty",
        "length_variance_weight",
        "te_form_kanji_penalty",
        "single_char_kanji_penalty",
        "boost_per_use",
        "max_boost",
        "nbest",
    ];
    let toml: String = default_toml()
        .lines()
        .map(|l| match l.split_once(" = ") {
            Some((key, _)) if bounded.contains(&key) => format!("{key} = {}\n", i64::MAX),
            _ => format!("{l}\n"),
        })
        .collect();
    init_custom(toml).unwrap();
    assert_eq!(settings().load_warnings().len(), bounded.len());
    assert_eq!(settings().candidates.nbest, MAX_NBEST);
    // The length-variance cap follows segment_penalty, not its default.
    assert_eq!(
        FeatureWeights::from_settings().length_variance_max,
        MAX_COST_KNOB
    );

    // Id 1 is a function word; every connection costs the i16 maximum.
    let costs = format!("2\n{}", "32767\n".repeat(4));
    let conn = ConnectionMatrix::from_text_with_roles(&costs, 1, 1, vec![0, 1]).unwrap();
    let e = |surface: &str, id: u16| DictEntry {
        surface: surface.into(),
        cost: i16::MAX,
        left_id: id,
        right_id: id,
        symbol: false,
    };
    // Each script class, single-char and longer readings, and て + kanji.
    let dict = TrieDictionary::from_entries(vec![
        ("か".to_string(), vec![e("可", 0), e("カ", 0), e("ka", 0)]),
        ("かき".to_string(), vec![e("書き", 0), e("柿", 0)]),
        ("かきかきか".to_string(), vec![e("書き書か", 0)]),
        ("き".to_string(), vec![e("木", 0), e("き", 0)]),
        ("て".to_string(), vec![e("て", 1), e("手", 0)]),
    ]);
    // About the length at which the session flushes typed kana (100 bytes).
    let reading: String = "かきてかきかきかきか".chars().cycle().take(33).collect();

    let mut history = UserHistory::new();
    for _ in 0..3 {
        history.record_at(
            &[
                ("かき".into(), "柿".into()),
                ("て".into(), "て".into()),
                ("かき".into(), "書き".into()),
            ],
            NOW,
        );
        history.record_at(&[(reading.clone(), reading.clone())], NOW);
    }
    // One use already reaches the cap, and more do not wrap past it.
    assert_eq!(history.unigram_boost("かき", "柿", NOW), MAX_COST_KNOB);

    for hist in [None, Some(&history)] {
        let ctx = ConversionContext::new(&dict, Some(&conn)).with_history(hist, NOW);
        let list = generate_candidates(&ctx, &reading, settings().candidates.max_results);
        assert!(list.paths.len() >= MAX_NBEST, "{}", list.paths.len());
        if hist.is_some() {
            assert_eq!(list.surfaces[0], reading, "the learned surface is #1");
        }
    }
}
