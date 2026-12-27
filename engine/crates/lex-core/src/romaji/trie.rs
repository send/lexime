use std::sync::OnceLock;

use lexime_trie::{DoubleArray, TrieSearch};

use super::config::{parse_romaji_toml, RomajiConfig, RomajiConfigError};
use super::table::DEFAULT_TOML;

/// The trie in effect. The one cell both `init_custom` and the first `global()`
/// fill, as in `settings` (#374).
static INSTANCE: OnceLock<RomajiTrie> = OnceLock::new();

#[derive(Debug, PartialEq)]
pub enum TrieLookupResult {
    None,
    Prefix,
    Exact(String),
    ExactAndPrefix(String),
}

pub struct RomajiTrie {
    da: DoubleArray<u8>,
    values: Vec<String>,
    load_warnings: Vec<String>,
}

impl RomajiTrie {
    fn from_toml(toml_str: &str) -> Result<Self, RomajiConfigError> {
        let RomajiConfig {
            mappings,
            load_warnings,
        } = parse_romaji_toml(toml_str)?;
        // BTreeMap is already sorted — DoubleArray build needs sorted keys
        let keys: Vec<&[u8]> = mappings.keys().map(|r| r.as_bytes()).collect();
        let da = DoubleArray::<u8>::build(&keys);
        let values = mappings.into_values().collect();
        Ok(Self {
            da,
            values,
            load_warnings,
        })
    }

    /// Put a custom TOML in effect. `AlreadyInitialized` once the trie is
    /// fixed, by an earlier call or by the first `global()`.
    pub fn init_custom(toml_content: String) -> Result<(), RomajiConfigError> {
        let trie = Self::from_toml(&toml_content)?;
        INSTANCE
            .set(trie)
            .map_err(|_| RomajiConfigError::AlreadyInitialized)
    }

    /// The trie in effect; the first call fixes it to the embedded default
    /// unless `init_custom` came before.
    pub fn global() -> &'static RomajiTrie {
        INSTANCE.get_or_init(|| {
            Self::from_toml(DEFAULT_TOML).expect("default romaji TOML must be valid")
        })
    }

    /// What the loaded file has that nothing reads
    /// ([`RomajiConfig::load_warnings`]); the embedded default has none.
    pub fn load_warnings(&self) -> &[String] {
        &self.load_warnings
    }

    pub fn lookup(&self, romaji: &str) -> TrieLookupResult {
        let pr = self.da.probe(romaji.as_bytes());
        match (pr.value, pr.has_children) {
            (None, false) => TrieLookupResult::None,
            (None, true) => TrieLookupResult::Prefix,
            (Some(id), false) => TrieLookupResult::Exact(self.values[id as usize].clone()),
            (Some(id), true) => TrieLookupResult::ExactAndPrefix(self.values[id as usize].clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vowel_exact() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("a"), TrieLookupResult::Exact("あ".into()));
    }

    #[test]
    fn test_prefix_k() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("k"), TrieLookupResult::Prefix);
    }

    #[test]
    fn test_prefix_q() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("q"), TrieLookupResult::Prefix);
    }

    #[test]
    fn test_symbol_hyphen() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("-"), TrieLookupResult::Exact("ー".into()));
    }

    #[test]
    fn test_youon_sha() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("sha"), TrieLookupResult::Exact("しゃ".into()));
    }

    #[test]
    fn test_chi_exact_or_prefix() {
        let trie = RomajiTrie::global();
        // "chi" matches ち and is also a prefix for "cho", "cha", etc.
        match trie.lookup("chi") {
            TrieLookupResult::Exact(ref k) | TrieLookupResult::ExactAndPrefix(ref k) => {
                assert_eq!(k, "ち");
            }
            other => panic!("expected Exact or ExactAndPrefix, got {:?}", other),
        }
    }

    #[test]
    fn test_ka_exact() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("ka"), TrieLookupResult::Exact("か".into()));
    }

    #[test]
    fn test_sh_prefix() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("sh"), TrieLookupResult::Prefix);
    }

    #[test]
    fn test_nn_exact() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("nn"), TrieLookupResult::Exact("ん".into()));
    }

    #[test]
    fn test_punctuation() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("."), TrieLookupResult::Exact("。".into()));
        assert_eq!(trie.lookup(","), TrieLookupResult::Exact("、".into()));
        assert_eq!(trie.lookup("?"), TrieLookupResult::Exact("？".into()));
    }

    #[test]
    fn test_z_sequences() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("zh"), TrieLookupResult::Exact("←".into()));
        assert_eq!(trie.lookup("zj"), TrieLookupResult::Exact("↓".into()));
        assert_eq!(trie.lookup("z."), TrieLookupResult::Exact("…".into()));
    }

    #[test]
    fn test_none_for_unknown() {
        let trie = RomajiTrie::global();
        assert_eq!(trie.lookup("xyz"), TrieLookupResult::None);
    }

    #[test]
    fn test_all_mappings_roundtrip() {
        let trie = RomajiTrie::global();
        let map = parse_romaji_toml(DEFAULT_TOML).unwrap();
        for (romaji, kana) in &map.mappings {
            match trie.lookup(romaji) {
                TrieLookupResult::Exact(ref k) | TrieLookupResult::ExactAndPrefix(ref k) => {
                    assert_eq!(k, kana, "mapping mismatch for romaji={romaji}");
                }
                other => panic!(
                    "expected Exact/ExactAndPrefix for {romaji}, got {:?}",
                    other
                ),
            }
        }
    }
}
