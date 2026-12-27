//! Reading the user's config files (settings.toml, romaji.toml): one parse that
//! also reports the keys nothing reads.

use serde::de::DeserializeOwned;

/// Deserialize a config file, with a warning for each key no field of `T`
/// reads, phrased for a human.
///
/// serde drops such keys without a word, so a retired key, a typo or one from
/// a newer version would quietly do nothing. `serde_ignored` sees every key the
/// derive skips, at any depth, from this one call: the structs stay the only
/// statement of what a file accepts, and a table added later is covered without
/// a list to keep in step. The keys of a map field are its data, all read, so
/// none is reported. The one blind spot is an internally tagged enum: serde
/// buffers it before picking the variant, so a stray key inside one is dropped
/// unreported.
///
/// An unread key never rejects the file: a custom file is taken whole or not
/// at all, and one such key must not revert the rest of it to the defaults.
pub(crate) fn parse<T: DeserializeOwned>(
    toml_str: &str,
) -> Result<(T, Vec<String>), toml::de::Error> {
    let mut unread = Vec::new();
    let value = serde_ignored::deserialize(toml::Deserializer::new(toml_str), |path| {
        unread.push(format!(
            "{} is not a key this version reads; it has no effect",
            toml_key_path(&path)
        ))
    })?;
    Ok((value, unread))
}

/// A key's path spelled the way TOML would write it, so the warning names the
/// key the user wrote: `"reranker.x" = 1` at the top level is one quoted key,
/// not `reranker.x`, which would point at a real setting.
fn toml_key_path(path: &serde_ignored::Path) -> String {
    use serde_ignored::Path;
    match path {
        Path::Root => String::new(),
        Path::Seq { parent, index } => join_key(toml_key_path(parent), &index.to_string()),
        Path::Map { parent, key } => {
            let bare = !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            let key = if bare {
                key.clone()
            } else {
                toml::Value::String(key.clone()).to_string()
            };
            join_key(toml_key_path(parent), &key)
        }
        Path::Some { parent }
        | Path::NewtypeStruct { parent }
        | Path::NewtypeVariant { parent } => toml_key_path(parent),
    }
}

fn join_key(parent: String, key: &str) -> String {
    if parent.is_empty() {
        key.to_string()
    } else {
        format!("{parent}.{key}")
    }
}
