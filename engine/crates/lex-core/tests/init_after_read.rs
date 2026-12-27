//! A custom config that arrives after the first read must be refused, not
//! accepted and ignored (#374). The singletons are per process, hence an
//! integration test of its own; the opposite order is `init_before_read.rs`.

use lex_core::romaji::{RomajiConfigError, RomajiTrie, TrieLookupResult};
use lex_core::settings::{default_toml, init_custom, settings, SettingsError};

#[test]
fn settings_init_after_read_is_an_error() {
    let before = settings().candidates.nbest;
    let toml = default_toml().replace("\nnbest = 20\n", "\nnbest = 7\n");
    assert_ne!(toml, default_toml(), "fixture: nbest replaced");
    let result = init_custom(toml);
    assert!(
        matches!(result, Err(SettingsError::AlreadyInitialized)),
        "{result:?}"
    );
    assert_eq!(settings().candidates.nbest, before);
}

#[test]
fn romaji_init_after_read_is_an_error() {
    let a = || RomajiTrie::global().lookup("a");
    assert_eq!(a(), TrieLookupResult::Exact("あ".into()));
    let result = RomajiTrie::init_custom("[mappings]\na = \"い\"\n".into());
    assert!(
        matches!(result, Err(RomajiConfigError::AlreadyInitialized)),
        "{result:?}"
    );
    assert_eq!(a(), TrieLookupResult::Exact("あ".into()));
}
