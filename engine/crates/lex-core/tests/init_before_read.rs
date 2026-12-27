//! The startup order: a custom config set before the first read takes effect,
//! an invalid one leaves the slot free (the caller goes on with the defaults
//! or a corrected file), and a second one is refused. Settings are read
//! before romaji is set, as the app's startup does (`AppContext.bootstrap`
//! asks for the load warnings in between). See `init_after_read.rs`.

use lex_core::romaji::{RomajiConfigError, RomajiTrie, TrieLookupResult};
use lex_core::settings::{default_toml, init_custom, settings, SettingsError};

#[test]
fn custom_configs_take_effect_in_startup_order() {
    let toml = default_toml().replace("\nnbest = 20\n", "\nnbest = 7\n");
    assert_ne!(toml, default_toml(), "fixture: nbest replaced");
    assert!(matches!(
        init_custom("broken {{{".into()),
        Err(SettingsError::Parse(_))
    ));
    init_custom(toml.clone()).unwrap();
    assert_eq!(settings().candidates.nbest, 7);
    assert!(settings().load_warnings().is_empty());
    assert!(matches!(
        init_custom(toml),
        Err(SettingsError::AlreadyInitialized)
    ));

    let romaji = "stray = 1\n[mappings]\na = \"い\"\n";
    assert!(matches!(
        RomajiTrie::init_custom("[mappings]\n".into()),
        Err(RomajiConfigError::Empty)
    ));
    RomajiTrie::init_custom(romaji.into()).unwrap();
    assert_eq!(
        RomajiTrie::global().lookup("a"),
        TrieLookupResult::Exact("い".into())
    );
    let warnings = RomajiTrie::global().load_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("stray "), "{warnings:?}");
    assert!(matches!(
        RomajiTrie::init_custom(romaji.into()),
        Err(RomajiConfigError::AlreadyInitialized)
    ));
}
