use tracing::{debug, debug_span};

use crate::dict::connection::ConnectionMatrix;
use crate::dict::Dictionary;
use crate::user_history::UserHistory;

use super::features::{FeatureConfig, FeatureWeights, PathFeatures, SegmentRerank};
use super::viterbi::ScoredPath;

/// The feature part of rerank's price: what rerank adds to a path's Viterbi
/// cost. Depends on the path alone, not on the population rerank saw — so a
/// path synthesised later (a variant offer) is priced exactly as rerank would
/// price the same segments. One exception sits in [`rerank`]: a lone path is
/// not priced.
pub(crate) struct FeaturePricer<'a> {
    fcfg: FeatureConfig<'a>,
    weights: FeatureWeights,
}

impl<'a> FeaturePricer<'a> {
    pub fn new(conn: Option<&'a ConnectionMatrix>, dict: Option<&'a dyn Dictionary>) -> Self {
        Self::with_weights(FeatureWeights::from_settings(), conn, dict)
    }

    fn with_weights(
        weights: FeatureWeights,
        conn: Option<&'a ConnectionMatrix>,
        dict: Option<&'a dyn Dictionary>,
    ) -> Self {
        // Only the single-kanji compound exemption requires dictionary lookups.
        let need_dict = weights.single_kanji != 0;
        Self {
            fcfg: FeatureConfig {
                conn,
                dict: if need_dict { dict } else { None },
            },
            weights,
        }
    }

    /// Feature adjustment rerank adds to `path`'s Viterbi cost: the path's
    /// features priced at the weights. The one price formula (the weight
    /// tuner prices candidates the same way).
    pub fn adjustment(&self, path: &ScoredPath) -> i64 {
        self.features(path).weighted_cost(&self.weights)
    }

    /// The features [`Self::adjustment`] prices, for the counts a display
    /// records (`latin_unit_unformed`).
    pub fn features(&self, path: &ScoredPath) -> PathFeatures {
        self.fcfg.extract(path)
    }

    /// What [`Self::adjustment`] is made of, for display: each segment's
    /// amounts, in path order, and the path-level length-variance term. Both
    /// read the same per-segment features `extract` sums, whose weights are
    /// linear, and the same `variance_cost`, so the segments' totals plus the term equal the
    /// adjustment (a test pins it).
    pub fn parts(&self, path: &ScoredPath) -> (Vec<SegmentRerank>, i64) {
        let segments = self
            .fcfg
            .segment_features(path)
            .map(|f| self.weights.segment(&f))
            .collect();
        (
            segments,
            self.fcfg.length_variance_cost(path, &self.weights),
        )
    }
}

/// Rerank N-best Viterbi paths by applying post-hoc features.
///
/// The Viterbi core handles dictionary cost + connection cost + segment penalty.
/// The reranker adds features that are ranking preferences rather than
/// search-quality parameters:
///
/// - **Length variance**: penalises uneven segment splits so that more uniform
///   segmentations are preferred when Viterbi costs are close. Capped at the
///   segment penalty ([`FeatureWeights::length_variance_max`])
/// - **Script cost**: penalises katakana / Latin surfaces and rewards mixed-script
///   (kanji+kana) surfaces — a ranking preference that doesn't affect search quality
/// - **Te-form kanji**: penalises a kanji segment right after a て/で function word
/// - **Single-char kanji**: penalises a one-character-reading kanji content word
///   that is not part of a dictionary compound with a neighbour
///
/// Rerank never drops a path (it takes a slice): the stages that select
/// candidates are cost-gap admission and the cut to n.
///
/// A lone path is returned unpriced (the return value is whether rerank
/// priced the paths). This keeps the behaviour from before
/// #366: pricing it would change what the variant offers built from it are
/// clamped against, and so their order.
///
/// The caller passes the pricer the variant offers use, so a path and an
/// offer with the same segments get the same features.
pub(crate) fn rerank(paths: &mut [ScoredPath], pricer: &FeaturePricer<'_>) -> bool {
    let _span = debug_span!("rerank", paths_in = paths.len()).entered();
    if paths.len() <= 1 {
        return false;
    }
    for p in paths.iter_mut() {
        p.viterbi_cost += pricer.adjustment(p);
    }
    paths.sort_by_key(|p| p.viterbi_cost);
    true
}

/// Breakdown of the history boost contributions for a single path.
///
/// Per-segment unigram/bigram sums are raw (pre-normalization). The actually
/// applied boost is `(unigram_sum + bigram_sum) / max(seg_count, 1) + whole_path_boost`,
/// available via [`Self::applied`].
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub struct HistoryBoostBreakdown {
    /// Sum of per-segment unigram boosts (before /seg_count normalization).
    pub unigram_sum: i64,
    /// Sum of per-pair bigram boosts (before /seg_count normalization).
    pub bigram_sum: i64,
    /// Whole-path unigram boost × 5 (not normalized).
    pub whole_path_boost: i64,
}

impl HistoryBoostBreakdown {
    /// Boost actually subtracted from viterbi_cost, given the path's segment count.
    pub fn applied(&self, seg_count: usize) -> i64 {
        let n = (seg_count.max(1)) as i64;
        (self.unigram_sum + self.bigram_sum) / n + self.whole_path_boost
    }
}

/// Compute the history boost breakdown for a single path without mutating it.
///
/// Mirrors the contribution logic used by [`history_rerank_at`] so callers
/// (e.g. `explain`) can inspect each component.
pub fn compute_history_boost(
    path: &ScoredPath,
    history: &UserHistory,
    conn: Option<&ConnectionMatrix>,
    now: u64,
) -> HistoryBoostBreakdown {
    let mut unigram_sum: i64 = 0;
    for seg in &path.segments {
        // Skip per-segment unigram boost for function-word segments (particles
        // like に/は/が, auxiliaries). These are grammatical glue, not lexical
        // choices: the user confirms them in nearly every sentence, so their
        // unigram boost saturates and would inflate ANY fragmented
        // mis-segmentation that isolates the particle (e.g. 代/に/段 for
        // だいにだん), burying the correct compound. Restricting per-segment
        // unigram boost to content words keeps it a homophone-disambiguation
        // signal. Whole-path and bigram boosts are unaffected.
        if conn.is_some_and(|c| c.is_function_word(seg.left_id)) {
            continue;
        }
        unigram_sum += history.unigram_boost(&seg.reading, &seg.surface, now);
    }
    let mut bigram_sum: i64 = 0;
    for pair in path.segments.windows(2) {
        bigram_sum +=
            history.bigram_boost(&pair[0].surface, &pair[1].reading, &pair[1].surface, now);
    }
    let whole_path_boost =
        history.unigram_boost(&path.full_reading(), &path.surface_key(), now) * 5;
    HistoryBoostBreakdown {
        unigram_sum,
        bigram_sum,
        whole_path_boost,
    }
}

/// Subtract `path`'s history boost from its price and record it on the path.
/// The one place a path becomes "learned" (`whole_path_boost > 0`): history
/// reranking calls it for the N-best, the Override stage for the paths it
/// creates after that, so the predicate means the same on the whole list.
pub(crate) fn apply_history_boost(
    path: &mut ScoredPath,
    history: &UserHistory,
    conn: Option<&ConnectionMatrix>,
    now: u64,
) {
    let breakdown = compute_history_boost(path, history, conn, now);
    let applied = breakdown.applied(path.segments.len());
    path.viterbi_cost -= applied;
    // Remember the boost so candidate generators running after this step
    // can recover the pre-boost cost (see `ScoredPath::pre_history_cost`).
    path.history_boost = applied;
    path.whole_path_boost = breakdown.whole_path_boost;
}

/// Put the cheapest learned path (`is_learned`, ties to the earlier) at
/// index 0; the others keep their order, except that a learned path it
/// replaces there goes back to its price position (before paths of equal
/// price, as the Override stage inserts). The one form both history
/// reranking and the Override stage leave the list in.
pub(crate) fn learned_first(paths: &mut [ScoredPath]) {
    let Some(i) = (0..paths.len())
        .filter(|&i| paths[i].is_learned())
        .min_by_key(|&i| (paths[i].viterbi_cost, i))
    else {
        return;
    };
    if i == 0 {
        return;
    }
    let demote = paths[0].is_learned();
    paths[..=i].rotate_right(1);
    if demote {
        let cost = paths[1].viterbi_cost;
        let k = (2..paths.len())
            .find(|&k| paths[k].viterbi_cost >= cost)
            .unwrap_or(paths.len());
        paths[1..k].rotate_left(1);
    }
}

/// Apply user-history boosts to N-best paths using the given `now`, then re-sort.
///
/// Callers that also want to inspect the breakdown (e.g. `explain`) should pass
/// the same `now` they used with [`compute_history_boost`]; otherwise the
/// stored breakdown can drift from the boost actually subtracted here when
/// execution crosses a second boundary.
///
/// Unigram and bigram boosts are subtracted from each path's cost so that
/// learned candidates float to the top. Because this operates on complete
/// paths (not individual lattice nodes), it cannot cause the fragmentation
/// problems that in-Viterbi boosting could.
///
/// Per-segment unigram boosts skip function-word segments (see
/// [`compute_history_boost`]) and are normalized by segment count, so
/// fragmented paths (e.g. き→機 + が + し + ます) cannot gain a structural
/// advantage by accumulating common-particle boosts across ALL prior
/// conversions. The whole-path boost is the strongest signal and is not
/// normalized — it only fires when this reading→surface was committed,
/// whole or as a phrase segment of a longer commit (unigrams are recorded
/// per phrase segment too). It is also recorded on the path: cost-gap
/// admission keeps such a path whatever its gap.
///
/// A learned path (`whole_path_boost > 0`) takes index 0: the cheapest of
/// them is moved to the front, the rest keep their price order. Among
/// learned paths price (and so decay) decides; a learned surface stays #1
/// until another is learned cheaper or it is deleted (Fn+Delete) or
/// evicted. The Override stage keeps that rule for the paths it adds.
pub fn history_rerank_at(
    paths: &mut [ScoredPath],
    history: &UserHistory,
    conn: Option<&ConnectionMatrix>,
    now: u64,
) {
    let _span = debug_span!("history_rerank", paths_count = paths.len()).entered();
    if paths.is_empty() {
        return;
    }
    for path in paths.iter_mut() {
        apply_history_boost(path, history, conn, now);
    }
    paths.sort_by_key(|p| p.viterbi_cost);
    learned_first(paths);
    debug!(top_cost = paths.first().map(|p| p.viterbi_cost));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::viterbi::{PathOrigin, RichSegment};
    use crate::dict::connection::ConnectionMatrix;
    use crate::dict::{DictEntry, Dictionary, SearchResult};
    use crate::settings::settings;

    /// Build a minimal ConnectionMatrix with the given roles vector.
    fn conn_with_roles(roles: Vec<u8>) -> ConnectionMatrix {
        let num_ids = roles.len() as u16;
        let costs = vec![0i16; num_ids as usize * num_ids as usize];
        ConnectionMatrix::new_owned(num_ids, 0, 0, roles, costs)
    }

    fn seg(reading: &str, surface: &str, left_id: u16) -> RichSegment {
        RichSegment {
            reading: reading.to_string(),
            surface: surface.to_string(),
            left_id,
            right_id: left_id,
            word_cost: 0,
        }
    }

    fn path(segments: Vec<RichSegment>, cost: i64) -> ScoredPath {
        ScoredPath::new(segments, cost, PathOrigin::Viterbi)
    }

    /// Build a minimal ConnectionMatrix with the given roles vector and
    /// function-word ID range.
    fn conn_with_roles_and_fw(roles: Vec<u8>, fw_min: u16, fw_max: u16) -> ConnectionMatrix {
        let num_ids = roles.len() as u16;
        let costs = vec![0i16; num_ids as usize * num_ids as usize];
        ConnectionMatrix::new_owned(num_ids, fw_min, fw_max, roles, costs)
    }

    #[test]
    fn te_form_kanji_penalty_applied() {
        // ID 2 = function word (fw_min=2, fw_max=2), ID 1 = content word
        let conn = conn_with_roles_and_fw(vec![0u8, 0, 0], 2, 2);

        // Path A: で + 見る (kanji after て/で FW) — te_kanji penalty applied
        // Path B: で + みる (hiragana after て/で FW) — no te_kanji penalty
        // Both start at cost=100.  After rerank the kanji path gets a
        // te_kanji penalty.  The script bonus for kanji may offset it, so we
        // only assert the cost *delta* equals the configured penalty.
        let mut with_kanji = vec![
            path(vec![seg("で", "で", 2), seg("みる", "見る", 1)], 100),
            path(vec![seg("で", "で", 2), seg("みる", "みる", 1)], 99999), // dummy
        ];
        let mut without_kanji = vec![
            path(vec![seg("で", "で", 2), seg("みる", "みる", 1)], 100),
            path(vec![seg("で", "で", 2), seg("みる", "見る", 1)], 99999), // dummy
        ];

        rerank(&mut with_kanji, &FeaturePricer::new(Some(&conn), None));
        rerank(&mut without_kanji, &FeaturePricer::new(Some(&conn), None));

        let kanji_cost = with_kanji
            .iter()
            .find(|p| p.segments[1].surface == "見る")
            .unwrap()
            .viterbi_cost;
        // Compare against a non-te baseline (は instead of で) to isolate
        // the te_penalty amount from the script cost difference.
        let te_penalty = settings().reranker.te_form_kanji_penalty;
        let mut baseline_kanji = vec![
            path(vec![seg("は", "は", 2), seg("みる", "見る", 1)], 100),
            path(vec![seg("は", "は", 2), seg("みる", "みる", 1)], 99999),
        ];
        rerank(&mut baseline_kanji, &FeaturePricer::new(Some(&conn), None));
        let baseline_kanji_cost = baseline_kanji
            .iter()
            .find(|p| p.segments[1].surface == "見る")
            .unwrap()
            .viterbi_cost;

        // te_penalty = (cost with te-form context) - (cost without te-form context)
        let actual_te_delta = kanji_cost - baseline_kanji_cost;
        assert_eq!(
            actual_te_delta, te_penalty,
            "te-form kanji penalty should add exactly {} to cost",
            te_penalty
        );
    }

    #[test]
    fn length_variance_excludes_fw_segments() {
        // Two paths with identical starting costs. Path A has a 2-char FW
        // segment that should be excluded; Path B has the same segment as CW.
        //   Path A (FW): [3, 2(FW), 3, 3] → FW excluded → variance of [3,3,3] = 0
        //   Path B (CW): [3, 2(CW), 3, 3] → all included → variance of [3,2,3,3] > 0
        let conn = conn_with_roles_and_fw(vec![0u8, 0, 0], 2, 2);

        let mut paths = vec![
            // Path A: "から" is FW (id=2)
            path(
                vec![
                    seg("きょう", "今日", 1),
                    seg("から", "から", 2), // FW
                    seg("いいい", "良い", 1),
                    seg("てんき", "天気", 1),
                ],
                100,
            ),
            // Path B: "から" is CW (id=1)
            path(
                vec![
                    seg("きょう", "今日", 1),
                    seg("から", "から", 1), // content word
                    seg("いいい", "良い", 1),
                    seg("てんき", "天気", 1),
                ],
                100,
            ),
        ];

        rerank(&mut paths, &FeaturePricer::new(Some(&conn), None));

        // The FW path should rank first (lower cost) because its 2-char
        // particle is excluded from the variance calculation.
        assert_eq!(paths[0].segments[1].left_id, 2, "FW path should rank first");
        assert!(
            paths[0].viterbi_cost < paths[1].viterbi_cost,
            "FW path cost ({}) should be less than CW path cost ({}) due to excluded FW variance",
            paths[0].viterbi_cost,
            paths[1].viterbi_cost
        );
    }

    /// The length-variance term of a path whose content words have these
    /// reading lengths, a particle after the first.
    fn variance_term(lengths: &[usize], weights: FeatureWeights) -> i64 {
        let conn = conn_with_roles_and_fw(vec![0u8, 0, 1], 2, 2);
        let mut segments: Vec<RichSegment> = lengths
            .iter()
            .map(|&n| seg(&"あ".repeat(n), "語", 1))
            .collect();
        segments.insert(1, seg("が", "が", 2));
        let p = path(segments, 100);
        let pricer = FeaturePricer::with_weights(weights, Some(&conn), None);
        let (parts, term) = pricer.parts(&p);
        let total: i64 = parts.iter().map(|r| r.total()).sum::<i64>() + term;
        assert_eq!(pricer.adjustment(&p), total, "price and display agree");
        term
    }

    /// #410: the term stops at the segment penalty, for two content words
    /// and for more; below it the value is `raw * weight / n²`.
    #[test]
    fn length_variance_is_capped_at_the_segment_penalty() {
        let shipped = FeatureWeights::from_settings;
        let max = settings().cost.segment_penalty;
        assert_eq!(shipped().length_variance_max, max);
        // 250 * (L - 2)²: 4000 at 6, 6250 at 7.
        assert_eq!(variance_term(&[6, 2], shipped()), 4000);
        assert_eq!(variance_term(&[7, 2], shipped()), max);
        assert_eq!(variance_term(&[16, 2], shipped()), max);
        // Three content words: raw 3 * 24 - 64 = 8, over 9.
        assert_eq!(variance_term(&[4, 2, 2], shipped()), 888);
        assert_eq!(variance_term(&[12, 2, 2], shipped()), max);
        // The cap is on the weighted term and follows its own value.
        let with = |length_variance, length_variance_max| FeatureWeights {
            length_variance,
            length_variance_max,
            ..shipped()
        };
        assert_eq!(variance_term(&[16, 2], with(10, max)), 490);
        assert_eq!(variance_term(&[16, 2], with(1000, 7000)), 7000);
        assert_eq!(variance_term(&[16, 2], with(1000, 0)), 0);
    }

    #[test]
    fn length_variance_excludes_single_char_segments() {
        // Single-char reading segments (verb inflections like し, き) should
        // be excluded from variance even when their POS is not FW.
        //   Path A: [4, 1(CW), 1(FW)] → exclude both 1-char → only [4] → no variance
        //   Path B: [4, 1(CW), 2]      → exclude 1-char CW  → [4, 2] → small variance
        // Without single-char exclusion, Path A would get a large penalty from [4,1].
        let conn = conn_with_roles_and_fw(vec![0u8, 0, 0], 2, 2);

        let mut paths = vec![
            // Path A: "し" is 1-char CW — should be excluded from variance
            path(
                vec![
                    seg("せつめい", "説明", 1),
                    seg("し", "し", 1), // 1-char CW (する連用形)
                    seg("て", "て", 2), // FW
                ],
                100,
            ),
            // Path B: "ある" is 2-char CW — included in variance
            path(
                vec![
                    seg("せつめい", "説明", 1),
                    seg("し", "し", 1), // 1-char CW
                    seg("ある", "ある", 1),
                ],
                100,
            ),
        ];

        rerank(&mut paths, &FeaturePricer::new(Some(&conn), None));

        // Path A should rank better: its 1-char segments are all excluded,
        // leaving no variance. Path B has [4, 2] with nonzero variance.
        assert_eq!(
            paths[0].segments[2].surface, "て",
            "path where single-char reading segments are excluded from length variance should rank first (no variance penalty)"
        );
        assert!(paths[0].viterbi_cost < paths[1].viterbi_cost);
    }

    /// A minimal dictionary for testing compound exemption.
    struct MockDict {
        entries: Vec<(String, Vec<DictEntry>)>,
    }

    impl MockDict {
        fn new(pairs: &[(&str, &str)]) -> Self {
            Self {
                entries: pairs
                    .iter()
                    .map(|&(reading, surface)| {
                        (
                            reading.to_string(),
                            vec![DictEntry {
                                surface: surface.to_string(),
                                cost: 5000,
                                left_id: 1,
                                right_id: 1,
                                symbol: false,
                            }],
                        )
                    })
                    .collect(),
            }
        }
    }

    impl Dictionary for MockDict {
        fn lookup(&self, reading: &str) -> Vec<DictEntry> {
            self.entries
                .iter()
                .find(|(r, _)| r == reading)
                .map(|(_, e)| e.clone())
                .unwrap_or_default()
        }
        fn predict(&self, _prefix: &str, _max_results: usize) -> Vec<SearchResult> {
            Vec::new()
        }
        fn common_prefix_search(&self, _query: &str) -> Vec<SearchResult> {
            Vec::new()
        }
    }

    /// Weight of the single-kanji penalty in these tests, the other weights
    /// 0 (the script term has no weight; the assertions read the penalty's
    /// own part): the shipped weight has been 0, and at 0 every assertion on
    /// the penalty passes whatever the predicate does.
    const SK: i64 = 1000;

    fn sk_pricer<'a>(
        conn: &'a ConnectionMatrix,
        dict: Option<&'a dyn Dictionary>,
    ) -> FeaturePricer<'a> {
        let weights = FeatureWeights {
            length_variance: 0,
            te_kanji: 0,
            single_kanji: SK,
            ..FeatureWeights::from_settings()
        };
        FeaturePricer::with_weights(weights, Some(conn), dict)
    }

    fn sk_adjustment(
        path: &ScoredPath,
        conn: &ConnectionMatrix,
        dict: Option<&dyn Dictionary>,
    ) -> i64 {
        sk_pricer(conn, dict)
            .parts(path)
            .0
            .iter()
            .map(|r| r.single_char_kanji_penalty)
            .sum()
    }

    #[test]
    fn single_char_kanji_penalty_applied_to_content_word() {
        // 確認します|値 (かくにんしますね): 値 is a content word (role 0).
        let conn = conn_with_roles(vec![0u8, 0]);
        let p = path(
            vec![seg("かくにんします", "確認します", 1), seg("ね", "値", 1)],
            100,
        );
        assert_eq!(sk_adjustment(&p, &conn, None), SK);
    }

    #[test]
    fn single_char_kanji_penalty_not_applied_to_suffix() {
        // 確認|史|ます|ね: 史 is 名詞,接尾 (role 2), not a content word.
        let conn = conn_with_roles_and_fw(vec![0u8, 0, 1, 2], 2, 2);
        let p = path(
            vec![
                seg("かくにん", "確認", 1),
                seg("し", "史", 3),
                seg("ます", "ます", 2),
                seg("ね", "ね", 2),
            ],
            100,
        );
        assert_eq!(sk_adjustment(&p, &conn, None), 0);
    }

    #[test]
    fn single_char_kanji_penalty_exempt_with_previous_segment_compound() {
        // 京|都 with 京都 (きょうと) in the dictionary.
        let conn = conn_with_roles(vec![0u8, 0]);
        let dict = MockDict::new(&[("きょうと", "京都")]);
        let p = path(vec![seg("きょう", "京", 1), seg("と", "都", 1)], 100);
        assert_eq!(sk_adjustment(&p, &conn, Some(&dict)), 0);
        assert_eq!(sk_adjustment(&p, &conn, None), SK);
    }

    #[test]
    fn single_char_kanji_penalty_exempt_with_next_segment_compound() {
        // 都|会 with 都会 (とかい) in the dictionary.
        let conn = conn_with_roles(vec![0u8, 0]);
        let dict = MockDict::new(&[("とかい", "都会")]);
        let p = path(vec![seg("と", "都", 1), seg("かい", "会", 1)], 100);
        assert_eq!(sk_adjustment(&p, &conn, Some(&dict)), 0);
        assert_eq!(sk_adjustment(&p, &conn, None), SK);
    }

    #[test]
    fn single_char_kanji_penalty_not_exempt_when_surface_mismatches() {
        // ますね is in the dictionary as 増根, not as ます根.
        let conn = conn_with_roles(vec![0u8, 0]);
        let dict = MockDict::new(&[("ますね", "増根")]);
        let p = path(vec![seg("ます", "ます", 1), seg("ね", "根", 1)], 100);
        assert_eq!(sk_adjustment(&p, &conn, Some(&dict)), SK);
    }

    #[test]
    fn single_char_kanji_penalty_not_applied_to_multi_char_reading() {
        let conn = conn_with_roles(vec![0u8, 0]);
        let multi = path(vec![seg("ねこ", "猫", 1)], 100);
        let single = path(vec![seg("ね", "根", 1)], 100);
        assert_eq!(sk_adjustment(&multi, &conn, None), 0);
        assert_eq!(sk_adjustment(&single, &conn, None), SK);
    }

    #[test]
    fn rerank_adds_the_pricers_adjustment() {
        let conn = conn_with_roles(vec![0u8, 0]);
        let pricer = sk_pricer(&conn, None);
        let mut paths = vec![
            path(vec![seg("ね", "根", 1)], 100),
            path(vec![seg("ね", "ね", 1)], 100),
        ];
        let expected: Vec<i64> = paths.iter().map(|p| 100 + pricer.adjustment(p)).collect();
        assert!(expected[0] != expected[1], "fixture: the prices differ");
        assert!(rerank(&mut paths, &pricer));
        let mut got: Vec<i64> = paths.iter().map(|p| p.viterbi_cost).collect();
        got.sort_unstable();
        let mut want = expected;
        want.sort_unstable();
        assert_eq!(got, want);
        assert!(paths[0].viterbi_cost <= paths[1].viterbi_cost);
    }

    /// `adjustment` is the production price (`extract` then the weights);
    /// explain shows it as per-segment parts plus the length-variance term.
    /// The segment terms are linear and the variance term is one amount (the
    /// cap included), so the two agree: every term live here.
    #[test]
    fn adjustment_equals_the_parts_it_is_displayed_as() {
        // 1 = content word, 2 = function word.
        let conn = conn_with_roles_and_fw(vec![0u8, 0, 1], 2, 2);
        let weights = FeatureWeights {
            length_variance: 7,
            te_kanji: 300,
            single_kanji: 1000,
            ..FeatureWeights::from_settings()
        };
        let pricer = FeaturePricer::with_weights(weights, Some(&conn), None);
        let paths = [
            path(
                vec![
                    seg("あいう", "あいう", 1),
                    seg("で", "で", 2),
                    seg("み", "見", 1),
                    seg("かきくけこ", "書き句", 1),
                ],
                100,
            ),
            path(vec![seg("ね", "根", 1)], 100),
            path(vec![seg("かくにん", "確認", 1), seg("ね", "値", 1)], 100),
        ];
        for p in &paths {
            let (parts, lv) = pricer.parts(p);
            let total: i64 = parts.iter().map(|r| r.total()).sum::<i64>() + lv;
            assert_eq!(pricer.adjustment(p), total);
        }
        let (parts, lv) = pricer.parts(&paths[0]);
        assert!(lv != 0, "fixture: the variance term is live");
        assert!(parts.iter().any(|r| r.te_form_kanji_penalty != 0));
        assert!(parts.iter().any(|r| r.single_char_kanji_penalty != 0));
    }

    #[test]
    fn single_char_kanji_feature_not_counted_for_function_word() {
        // Verify that single-char kanji feature count is 0 for FW segments
        // regardless of the configured penalty weight.
        // ID 2 has role=1 (FW) so feature extraction skips it (role != 0).
        let conn = conn_with_roles_and_fw(vec![0u8, 0, 1], 2, 2);

        // CW single-char kanji — should count
        let cw_path = path(vec![seg("ね", "根", 1)], 100);
        let fcfg = FeatureConfig {
            conn: Some(&conn),
            dict: None,
        };
        let cw_features = fcfg.extract(&cw_path);
        assert_eq!(
            cw_features.single_kanji_count, 1,
            "CW single-char kanji should be counted"
        );

        // FW single-char — should NOT count (role checked)
        let fw_path = path(vec![seg("ね", "根", 2)], 100); // FW POS
        let fw_features = fcfg.extract(&fw_path);
        assert_eq!(
            fw_features.single_kanji_count, 0,
            "FW should not trigger single-char kanji feature"
        );
    }

    #[test]
    fn te_form_kanji_feature_not_counted_for_non_te_function_word() {
        // Verify that te_kanji_count is 0 when the preceding FW is not て/で.
        let conn = conn_with_roles_and_fw(vec![0u8, 0, 0], 2, 2);

        // "は" (FW, not て/で) + "見る" (kanji) — should NOT trigger te-form
        let ha_path = path(vec![seg("は", "は", 2), seg("みる", "見る", 1)], 100);
        let fcfg = FeatureConfig {
            conn: Some(&conn),
            dict: None,
        };
        let ha_features = fcfg.extract(&ha_path);
        assert_eq!(
            ha_features.te_kanji_count, 0,
            "は is not て/で — no te-form kanji"
        );

        // "で" (FW, て/で) + "見る" (kanji) — should trigger te-form
        let de_path = path(vec![seg("で", "で", 2), seg("みる", "見る", 1)], 100);
        let de_features = fcfg.extract(&de_path);
        assert_eq!(
            de_features.te_kanji_count, 1,
            "で + kanji should trigger te-form"
        );
    }
}
