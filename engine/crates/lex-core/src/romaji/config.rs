use std::collections::BTreeMap;

use serde::Deserialize;

use crate::config_toml;

/// A romaji.toml, parsed and validated.
#[derive(Debug, Deserialize)]
pub struct RomajiConfig {
    /// romaji → kana, sorted. Every key in the table is the user's data.
    pub mappings: BTreeMap<String, String>,
    /// The keys outside `[mappings]`, which nothing reads, phrased for a human.
    #[serde(skip)]
    pub load_warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RomajiConfigError {
    #[error("TOML parse error: {0}")]
    Parse(String),
    #[error("[mappings] table is empty")]
    Empty,
    #[error("non-ASCII key: {0}")]
    NonAsciiKey(String),
    #[error("empty value for key: {0}")]
    EmptyValue(String),
    #[error("romaji trie already initialized")]
    AlreadyInitialized,
}

/// Parse and validate a romaji.toml. A key nothing reads is accepted and
/// reported in [`RomajiConfig::load_warnings`], as in settings.toml.
pub fn parse_romaji_toml(toml_str: &str) -> Result<RomajiConfig, RomajiConfigError> {
    let (mut config, unread): (RomajiConfig, _) =
        config_toml::parse(toml_str).map_err(|e| RomajiConfigError::Parse(e.to_string()))?;
    config.load_warnings = unread;

    if config.mappings.is_empty() {
        return Err(RomajiConfigError::Empty);
    }

    for (key, value) in &config.mappings {
        if !key.is_ascii() {
            return Err(RomajiConfigError::NonAsciiKey(key.clone()));
        }
        if value.is_empty() {
            return Err(RomajiConfigError::EmptyValue(key.clone()));
        }
    }

    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_toml() {
        let toml = r#"
[mappings]
a = "あ"
ka = "か"
"#;
        let map = parse_romaji_toml(toml).unwrap().mappings;
        assert_eq!(map.len(), 2);
        assert_eq!(map["a"], "あ");
        assert_eq!(map["ka"], "か");
    }

    #[test]
    fn parse_default_toml() {
        let config = parse_romaji_toml(super::super::table::DEFAULT_TOML).unwrap();
        let n = config.mappings.len();
        assert!(n > 250, "expected 250+ mappings, got {n}");
        assert_eq!(config.load_warnings, &[] as &[String]);
    }

    #[test]
    fn unread_keys_warn_and_the_mappings_are_kept() {
        // A stray key and a misspelled table are reported; inside [mappings]
        // any key is data, whatever it looks like.
        let toml = r#"
stray = 1
[mapings]
ka = "か"
[mappings]
a = "あ"
mappings = "ん"
"a.b" = "い"
"#;
        let config = parse_romaji_toml(toml).unwrap();
        let keys: Vec<_> = config.mappings.keys().collect();
        assert_eq!(keys, ["a", "a.b", "mappings"]);
        assert_eq!(
            config.load_warnings,
            ["stray", "mapings"]
                .map(|k| format!("{k} is not a key this version reads; it has no effect"))
        );
    }

    #[test]
    fn error_empty_mappings() {
        let toml = "[mappings]\n";
        let err = parse_romaji_toml(toml).unwrap_err();
        assert!(matches!(err, RomajiConfigError::Empty));
    }

    #[test]
    fn error_non_ascii_key() {
        let toml = "
[mappings]
\"あ\" = \"a\"
";
        let err = parse_romaji_toml(toml).unwrap_err();
        assert!(matches!(err, RomajiConfigError::NonAsciiKey(_)));
    }

    #[test]
    fn error_empty_value() {
        let toml = r#"
[mappings]
a = ""
"#;
        let err = parse_romaji_toml(toml).unwrap_err();
        assert!(matches!(err, RomajiConfigError::EmptyValue(_)));
    }

    #[test]
    fn error_invalid_toml() {
        let err = parse_romaji_toml("not valid toml {{{").unwrap_err();
        assert!(matches!(err, RomajiConfigError::Parse(_)));
    }
}
