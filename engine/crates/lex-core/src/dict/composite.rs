use std::collections::HashMap;
use std::sync::Arc;

use super::connection::ConnectionMatrix;
use super::{DictEntry, DictError, Dictionary, SearchResult, TrieDictionary};
use crate::user_dict::{UserDictionary, UserWordLayer};

/// A dictionary that merges results from multiple layers.
///
/// Layers are searched in order; later layers have higher priority.
/// Duplicate entries (same reading + surface) are deduplicated, keeping
/// the lowest cost across all layers.
pub struct CompositeDictionary {
    layers: Vec<Arc<dyn Dictionary>>,
}

impl CompositeDictionary {
    pub fn new(layers: Vec<Arc<dyn Dictionary>>) -> Self {
        Self { layers }
    }

    /// The system dictionary under the user words: the one way user words
    /// become a layer. They take the POS id `system` carries; it is an error
    /// if there is none, or if it is outside `conn` (whose cost lookup returns
    /// 0 for an id out of range).
    pub fn with_user_words(
        system: TrieDictionary,
        words: Arc<UserDictionary>,
        conn: Option<&ConnectionMatrix>,
    ) -> Result<Self, DictError> {
        let pos_id = system.user_pos_id().ok_or(DictError::MissingUserPosId)?;
        if let Some(conn) = conn {
            if pos_id.get() >= conn.num_ids() {
                return Err(DictError::UserPosIdOutOfRange {
                    id: pos_id.get(),
                    num_ids: conn.num_ids(),
                });
            }
        }
        Ok(Self::new(vec![
            Arc::new(system),
            Arc::new(UserWordLayer::new(words, pos_id)),
        ]))
    }
}

/// Keep the first entry per `key` in [`DictEntry::lookup_order`] (words by
/// cost, then symbols: a word beats an equal symbol, whose cost is a row index
/// and not comparable), and order by it. Stable: entries of
/// equal cost keep first-seen order (layer order, then each layer's own
/// order), so the lattice — and every equal-cost tie decided by node order —
/// is the same on every lookup.
fn dedup_cheapest<K: std::hash::Hash + Eq>(
    entries: Vec<DictEntry>,
    key: impl Fn(&DictEntry) -> K,
) -> Vec<DictEntry> {
    let mut index: HashMap<K, usize> = HashMap::new();
    let mut result: Vec<DictEntry> = Vec::with_capacity(entries.len());
    for e in entries {
        match index.entry(key(&e)) {
            std::collections::hash_map::Entry::Occupied(slot) => {
                let existing = &mut result[*slot.get()];
                if e.lookup_order() < existing.lookup_order() {
                    *existing = e;
                }
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(result.len());
                result.push(e);
            }
        }
    }
    result.sort_by_key(DictEntry::lookup_order);
    result
}

/// Deduplicate entries by surface, keeping the lowest cost for each.
fn dedup_entries(entries: Vec<DictEntry>) -> Vec<DictEntry> {
    dedup_cheapest(entries, |e| e.surface.clone())
}

/// Deduplicate entries by (surface, left_id, right_id), preserving POS variants.
///
/// Unlike `dedup_entries` (which collapses by surface only), this keeps all
/// POS variants so that the Viterbi lattice can score connection costs correctly.
fn merge_entries(entries: Vec<DictEntry>) -> Vec<DictEntry> {
    dedup_cheapest(entries, |e| (e.surface.clone(), e.left_id, e.right_id))
}

/// Merge search results by reading, preserving POS variants within each reading.
fn merge_results(results: Vec<SearchResult>) -> Vec<SearchResult> {
    let mut by_reading: HashMap<String, Vec<DictEntry>> = HashMap::new();
    for sr in results {
        by_reading.entry(sr.reading).or_default().extend(sr.entries);
    }
    let mut merged: Vec<SearchResult> = by_reading
        .into_iter()
        .map(|(reading, entries)| SearchResult {
            reading,
            entries: merge_entries(entries),
        })
        .collect();
    merged.sort_by(|a, b| a.reading.cmp(&b.reading));
    merged
}

impl Dictionary for CompositeDictionary {
    fn lookup(&self, reading: &str) -> Vec<DictEntry> {
        let mut all = Vec::new();
        for layer in &self.layers {
            all.extend(layer.lookup(reading));
        }
        dedup_entries(all)
    }

    fn predict(&self, prefix: &str, max_results: usize) -> Vec<SearchResult> {
        let mut all = Vec::new();
        for layer in &self.layers {
            all.extend(layer.predict(prefix, max_results));
        }
        let mut merged = merge_results(all);
        merged.truncate(max_results);
        merged
    }

    fn common_prefix_search(&self, query: &str) -> Vec<SearchResult> {
        let mut all = Vec::new();
        for layer in &self.layers {
            all.extend(layer.common_prefix_search(query));
        }
        merge_results(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::TrieDictionary;

    fn layer_a() -> Arc<dyn Dictionary> {
        let entries = vec![
            (
                "きょう".to_string(),
                vec![
                    DictEntry {
                        surface: "今日".to_string(),
                        cost: 3000,
                        left_id: 100,
                        right_id: 100,
                        symbol: false,
                    },
                    DictEntry {
                        surface: "京".to_string(),
                        cost: 5000,
                        left_id: 101,
                        right_id: 101,
                        symbol: false,
                    },
                ],
            ),
            (
                "は".to_string(),
                vec![DictEntry {
                    surface: "は".to_string(),
                    cost: 2000,
                    left_id: 200,
                    right_id: 200,
                    symbol: false,
                }],
            ),
        ];
        Arc::new(TrieDictionary::from_entries(entries))
    }

    fn layer_b() -> Arc<dyn Dictionary> {
        let entries = vec![
            (
                "きょう".to_string(),
                vec![
                    DictEntry {
                        surface: "今日".to_string(),
                        cost: 2000, // lower cost override
                        left_id: 100,
                        right_id: 100,
                        symbol: false,
                    },
                    DictEntry {
                        surface: "教".to_string(),
                        cost: 4000, // new entry
                        left_id: 102,
                        right_id: 102,
                        symbol: false,
                    },
                ],
            ),
            (
                "きょうと".to_string(),
                vec![DictEntry {
                    surface: "京都".to_string(),
                    cost: 3500,
                    left_id: 103,
                    right_id: 103,
                    symbol: false,
                }],
            ),
        ];
        Arc::new(TrieDictionary::from_entries(entries))
    }

    #[test]
    fn test_lookup_merges_and_deduplicates() {
        let dict = CompositeDictionary::new(vec![layer_a(), layer_b()]);
        let results = dict.lookup("きょう");
        let surfaces: Vec<&str> = results.iter().map(|e| e.surface.as_str()).collect();
        // Should contain all unique surfaces
        assert!(surfaces.contains(&"今日"));
        assert!(surfaces.contains(&"京"));
        assert!(surfaces.contains(&"教"));
        // "今日" should have the lower cost (2000 from layer_b)
        let kyou = results.iter().find(|e| e.surface == "今日").unwrap();
        assert_eq!(kyou.cost, 2000);
        // No duplicates
        assert_eq!(results.len(), 3);
    }

    #[test]
    fn test_lookup_empty_layers() {
        let dict = CompositeDictionary::new(vec![]);
        assert!(dict.lookup("きょう").is_empty());
    }

    #[test]
    fn test_lookup_single_layer() {
        let dict = CompositeDictionary::new(vec![layer_a()]);
        let results = dict.lookup("きょう");
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn test_lookup_not_found() {
        let dict = CompositeDictionary::new(vec![layer_a(), layer_b()]);
        assert!(dict.lookup("そんざい").is_empty());
    }

    #[test]
    fn test_predict_merges() {
        let dict = CompositeDictionary::new(vec![layer_a(), layer_b()]);
        let results = dict.predict("きょう", 100);
        let readings: Vec<&str> = results.iter().map(|r| r.reading.as_str()).collect();
        // Should have both "きょう" (merged) and "きょうと" (from layer_b)
        assert!(readings.contains(&"きょう"));
        assert!(readings.contains(&"きょうと"));
        // "きょう" entries should be merged and deduplicated
        let kyou = results.iter().find(|r| r.reading == "きょう").unwrap();
        assert_eq!(kyou.entries.len(), 3); // 今日, 京, 教
    }

    #[test]
    fn test_common_prefix_search_merges() {
        let dict = CompositeDictionary::new(vec![layer_a(), layer_b()]);
        let results = dict.common_prefix_search("きょうは");
        let readings: Vec<&str> = results.iter().map(|r| r.reading.as_str()).collect();
        // Common prefix search on "きょうは" should find "きょう" (3-char prefix)
        assert!(readings.contains(&"きょう"));
        // Entries for "きょう" should be merged from both layers
        let kyou = results.iter().find(|r| r.reading == "きょう").unwrap();
        assert_eq!(kyou.entries.len(), 3); // 今日, 京, 教
    }

    #[test]
    fn test_predict_max_results() {
        let dict = CompositeDictionary::new(vec![layer_a(), layer_b()]);
        let results = dict.predict("きょう", 1);
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn test_merge_preserves_pos_variants() {
        // Same surface "で" with different POS IDs — both must survive
        let layer = Arc::new(TrieDictionary::from_entries(vec![(
            "で".to_string(),
            vec![
                DictEntry {
                    surface: "で".to_string(),
                    cost: 3000,
                    left_id: 200, // 助詞
                    right_id: 200,
                    symbol: false,
                },
                DictEntry {
                    surface: "で".to_string(),
                    cost: 3500,
                    left_id: 300, // 助動詞
                    right_id: 300,
                    symbol: false,
                },
            ],
        )]));
        let dict = CompositeDictionary::new(vec![layer]);
        let results = dict.common_prefix_search("でてこない");
        let de = results.iter().find(|r| r.reading == "で").unwrap();
        // Both POS variants must be preserved for correct Viterbi scoring
        assert_eq!(de.entries.len(), 2);
        let pos_ids: Vec<u16> = de.entries.iter().map(|e| e.left_id).collect();
        assert!(pos_ids.contains(&200));
        assert!(pos_ids.contains(&300));
    }

    #[test]
    fn test_dedup_keeps_lowest_cost() {
        let entries = vec![
            DictEntry {
                surface: "今日".to_string(),
                cost: 5000,
                left_id: 0,
                right_id: 0,
                symbol: false,
            },
            DictEntry {
                surface: "今日".to_string(),
                cost: 2000,
                left_id: 1,
                right_id: 1,
                symbol: false,
            },
            DictEntry {
                surface: "今日".to_string(),
                cost: 3000,
                left_id: 2,
                right_id: 2,
                symbol: false,
            },
        ];
        let deduped = dedup_entries(entries);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].cost, 2000);
    }

    #[test]
    fn equal_cost_entries_keep_layer_order_on_every_lookup() {
        let entry = |surface: &str| DictEntry {
            surface: surface.to_string(),
            cost: 4000,
            left_id: 300,
            right_id: 300,
            symbol: false,
        };
        let layer = |surfaces: &[&str]| -> Arc<dyn Dictionary> {
            Arc::new(TrieDictionary::from_entries(vec![(
                "かき".to_string(),
                surfaces.iter().map(|s| entry(s)).collect(),
            )]))
        };
        let dict = CompositeDictionary::new(vec![
            layer(&["柿", "牡蠣", "夏期"]),
            layer(&["下記", "火気", "柿"]),
        ]);
        let expected = ["柿", "牡蠣", "夏期", "下記", "火気"];
        for _ in 0..100 {
            let surfaces: Vec<String> =
                dict.lookup("かき").into_iter().map(|e| e.surface).collect();
            assert_eq!(surfaces, expected);
            let prefix = dict.common_prefix_search("かき");
            let surfaces: Vec<&str> = prefix[0]
                .entries
                .iter()
                .map(|e| e.surface.as_str())
                .collect();
            assert_eq!(surfaces, expected);
        }
    }
}
