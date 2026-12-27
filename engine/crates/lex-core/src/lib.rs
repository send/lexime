#[cfg(not(target_endian = "little"))]
compile_error!("lex-core requires a little-endian platform");

pub mod candidates;
pub(crate) mod config_toml;
pub mod converter;
pub mod dict;
pub(crate) mod numeric;
pub(crate) mod persist;
pub mod romaji;
pub mod settings;
pub mod snippets;
pub mod unicode;
pub mod user_dict;
pub mod user_history;
