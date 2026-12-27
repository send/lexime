//! Global settings loaded from TOML, following the same OnceLock pattern as romaji config.
//!
//! - `init_custom(toml_content)` sets the settings before the first `settings()`
//!   call; after it, it is an error
//! - `settings()` returns `&'static Settings` (lazy-init singleton)
//! - Default values are embedded via `include_str!("default_settings.toml")`

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::snippets::SnippetVariable;

pub const DEFAULT_SETTINGS_TOML: &str = include_str!("default_settings.toml");

/// The settings in effect. The one cell both `init_custom` and the first
/// `settings()` fill, so a custom file is either what `settings()` returns or
/// an error — never stored somewhere nothing reads it (#374).
static INSTANCE: OnceLock<Settings> = OnceLock::new();

/// Put a custom TOML in effect. `AlreadyInitialized` once the settings are
/// fixed, by an earlier call or by the first `settings()`.
pub fn init_custom(toml_content: String) -> Result<(), SettingsError> {
    let settings = parse_settings_toml(&toml_content)?;
    INSTANCE
        .set(settings)
        .map_err(|_| SettingsError::AlreadyInitialized)
}

/// The settings in effect; the first call fixes them to the embedded defaults
/// unless `init_custom` came before.
pub fn settings() -> &'static Settings {
    INSTANCE.get_or_init(|| {
        parse_settings_toml(DEFAULT_SETTINGS_TOML).expect("default settings TOML must be valid")
    })
}

/// Returns the embedded default settings TOML content.
pub fn default_toml() -> &'static str {
    DEFAULT_SETTINGS_TOML
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("TOML parse error: {0}")]
    Parse(String),
    #[error("invalid value for {field}: {reason}")]
    InvalidValue { field: String, reason: String },
    #[error("settings already initialized")]
    AlreadyInitialized,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Settings {
    pub cost: CostSettings,
    pub reranker: RerankerSettings,
    pub history: HistorySettings,
    pub candidates: CandidateSettings,
    #[serde(default)]
    pub snippets: SnippetSettings,
    #[serde(default)]
    keymap: HashMap<String, Vec<String>>,
    /// The keymap the engine actually reads, in canonical form: one entry per
    /// key code, sides that are not remaps already dropped. `parse_keymap` is
    /// the only thing that builds it.
    #[serde(skip)]
    keymap_parsed: BTreeMap<u16, KeyRemap>,
    /// See [`Settings::load_warnings`]. Each is recorded by the pass that made
    /// the decision rather than re-derived here, so the report cannot disagree with
    /// the settings about what the file does.
    #[serde(skip)]
    load_warnings: Vec<String>,
}

/// One key code's remap, as resolved by `parse_keymap`. `None` on a side means
/// that side is not remapped — never "remap to nothing", which would commit `""`
/// and end the host's marked-text session while inserting nothing (SPEC.md §
/// 不変条件（marked text と session の同期）③). `usable_side` is the only thing
/// that fills these in, and it never produces `Some("")`; the type does not
/// forbid it, the single construction site does.
#[derive(Debug, Clone)]
struct KeyRemap {
    normal: Option<String>,
    shifted: Option<String>,
}

impl Settings {
    /// Look up a remapped key by key_code and shift state. `None` = not
    /// remapped, so the caller sends the key through its normal path.
    ///
    /// A lookup, not a search: `parse_keymap` has already picked the single
    /// entry per key code and turned the sides that are not remaps into `None`,
    /// so an unmapped side has no shadowed entry to fall through to.
    pub fn keymap_get(&self, key_code: u16, has_shift: bool) -> Option<&str> {
        let remap = self.keymap_parsed.get(&key_code)?;
        if has_shift {
            remap.shifted.as_deref()
        } else {
            remap.normal.as_deref()
        }
    }

    /// Parse the snippet trigger string into a structured key descriptor.
    pub fn snippet_trigger(&self) -> Option<TriggerKey> {
        parse_trigger_string(&self.snippets.trigger)
    }

    /// Entries the loader kept but will not act on as written, phrased for a
    /// human, so the caller that owns the config can tell the user.
    ///
    /// Same shape as `SnippetStore::unusable_keys`, down to the crossing: the
    /// load path keeps the file and drops what it cannot use, and a separate
    /// query makes the drop visible. `settings_load_warnings` puts this over
    /// the FFI and the frontend reports it after a successful load — engine
    /// `tracing` does not reach the shipped build, so logging here would be the
    /// silent failure this exists to prevent. `dictool settings-validate`
    /// prints the same list for a file the user has not loaded yet, and lextool
    /// prints it for the file it loads.
    ///
    /// Four kinds:
    ///
    /// - a key no setting reads — a retired setting, a typo, or one from a newer
    ///   version — named by its TOML key path. Its value is not looked at.
    ///   `parse_settings_toml` records these, at any depth except inside a
    ///   snippet variable entry;
    /// - a number of the right form that the engine cannot use — above the
    ///   setting's upper bound, or NaN — with the value used instead
    ///   (`replace_unusable_values`);
    /// - an empty mapping, which `keymap_get` reports as unmapped;
    /// - several table entries naming the same key code. `u16::from_str` accepts
    ///   `10`, `010` and `+10` alike, and the raw TOML table is keyed on the
    ///   *string*, so those are three distinct entries resolving to one code.
    ///   Only one can win; `parse_keymap` picks it and this says which.
    ///
    /// `parse_keymap` records the last two as it makes each decision. Nothing here
    /// re-derives which entry won or which side was dropped, which is why the
    /// report and `keymap_get` cannot describe different files.
    pub fn load_warnings(&self) -> &[String] {
        &self.load_warnings
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CostSettings {
    pub segment_penalty: i64,
    pub mixed_script_bonus: i64,
    /// Script price of an all-katakana segment, and of a Latin unit formed
    /// right after a typed digit (`cost::segment_script`) — one price for
    /// both foreign scripts, so changing it moves both.
    pub katakana_penalty: i64,
    pub pure_kanji_bonus: i64,
    /// Penalty for a segment containing Latin letters, except a Latin unit
    /// formed right after a typed digit (priced as `katakana_penalty`).
    pub latin_penalty: i64,
    pub unknown_word_cost: i16,
}

/// Default length variance weight (shared with FeatureWeights::default()).
pub const DEFAULT_LENGTH_VARIANCE_WEIGHT: i64 = 1000;
/// Default te-form kanji penalty (shared with FeatureWeights::default()).
pub const DEFAULT_TE_FORM_KANJI_PENALTY: i64 = 2000;
/// Default single-char kanji penalty (shared with FeatureWeights::default()).
pub const DEFAULT_SINGLE_CHAR_KANJI_PENALTY: i64 = 0;

#[derive(Debug, Clone, Deserialize)]
pub struct RerankerSettings {
    pub length_variance_weight: i64,
    #[serde(default = "default_te_form_kanji_penalty")]
    pub te_form_kanji_penalty: i64,
    #[serde(default = "default_single_char_kanji_penalty")]
    pub single_char_kanji_penalty: i64,
}

fn default_te_form_kanji_penalty() -> i64 {
    DEFAULT_TE_FORM_KANJI_PENALTY
}

fn default_single_char_kanji_penalty() -> i64 {
    DEFAULT_SINGLE_CHAR_KANJI_PENALTY
}

/// Default half-life of a learned boost, in hours.
pub const DEFAULT_HALF_LIFE_HOURS: f64 = 168.0;

/// Upper bound on the cost-like knobs: every penalty, bonus and weight in
/// `[cost]` and `[reranker]`, and `history.boost_per_use` / `max_boost`
/// (`for_each_cost_knob` is the list).
///
/// The largest power of ten the tightest product holds: a history entry's
/// `frequency` (u32) times `boost_per_use`. A path's sums stay far inside i64
/// too; the largest, the length-variance term, is at most `chars³ / 2` times
/// its weight, which fits up to about 2600 characters. Typed kana is flushed
/// at about 100 bytes; the inputs that skip that check do not come near 2600.
/// Word and connection costs are i16, so at the bound a knob already outweighs
/// everything else and clamping to it changes no intent.
pub const MAX_COST_KNOB: i64 = 1_000_000_000;
const _: () = assert!((u32::MAX as i64).checked_mul(MAX_COST_KNOB).is_some());

/// Upper bound on `candidates.nbest`.
///
/// N-best work grows faster than n. Instructions per reading to build the
/// candidate list, with a history, against the default 20: 3x at 50, 7x at
/// 100, 19x at 200, 79x at 500 (#370). In time, at 100, that is on the order of
/// 10 ms for an average reading and 200 ms for a 32-kana one; past it the list
/// visibly lags the typing.
pub const MAX_NBEST: usize = 100;

#[derive(Debug, Clone, Deserialize)]
pub struct HistorySettings {
    pub boost_per_use: i64,
    pub max_boost: i64,
    /// `inf` is valid: learned boosts never decay.
    pub half_life_hours: f64,
    pub max_unigrams: usize,
    pub max_bigrams: usize,
}

/// Default upper bound on a candidate's cost above the pre-history #1.
///
/// Chosen by a rule, not by hand (re-decided in #375). Replay the commit
/// log's rank>0 selections without history; lost(T) counts the selections
/// listed by the same binary with the bound disabled (`i64::MAX`) and not
/// listed at T. T is the smallest value on the 2000 grid for which
/// (b1) lost(T) ≤ 1% of selections, (b1m) lost(T − 2000) ≤ 1% too (a
/// margin of one bin against price drift), and (b3) both accuracy corpora
/// pass at both widths with every window (windows that pin admission are
/// re-picked first). The verdict is taken on the configuration that would
/// ship — a new T also moves the policy offsets below — and a `--settings`
/// arm only narrows the candidates. The incumbent is held while no
/// verdict exists, even when it fails a criterion; the failing criterion
/// is recorded here. A change that moves prices restarts the evaluation.
/// Selections pushed off page 1 belong in (b1) too, but against which
/// baseline is undecided (#375); until then (b1) counts lost only.
/// Evidence for raising T comes almost only from rows logged before
/// admission existed (later rows cannot show a surface admission
/// dropped, unless it was learned), so (b1) passing at a higher T as the
/// log grows is not by itself a reason to raise it: each run also states
/// (b1) on those rows.
///
/// Latest run, 2026-12-25 (#375): no T on the grid passes, so 8000 is held.
/// Measured on the shipping configuration, on main after the unit symbols
/// (#409, #411, #412, #414), over 1164 selections (1% = 11.64): lost
/// 39 / 12 / 4 / 2 / 0 at 4000 to 12000. 8000 fails only (b1m), the margin,
/// and by one selection (12 at 6000); its own (b1) passes (4), and so does
/// (b3). (b3) fails at 4000 and 6000 on the `こくさいかんけい` window, and at
/// 10000 and 12000 on the `まいくろびょう` history window (μs in the top 4).
/// On the 445 rows before admission, lost is 4 at 8000, within their 1%
/// (4.45).
///
/// Earlier runs, for the record. The first three counted lost + pushed off
/// page 1. The first compared against main before admission existed, close
/// to the bound disabled; the next two compared against main at its default
/// T, so at 8000 they show only what the change itself moved and are not
/// lost counts. They also applied a since-retired criterion, (b2′): at most
/// 0.5% of selections in (T − 2000, T].
/// - 2026-09-28: 443 selections, 4 at 8000 (5 at 6000).
/// - 2026-10-01 (#353): 505 selections, 1 at 8000, 3 at 6000 (vs main).
/// - 2026-10-14 (#366): 589 selections, 0 at 8000 (vs main); no T passed
///   (b2′) and (b3) together.
/// - 2026-10-19 (#375): 594 selections (445 before admission), lost
///   24 / 6 / 4 / 2 / 0 at 4000 to 12000. (b1) passes from 8000 (4 ≤ 4.45
///   on the pre-admission rows too); (b1m) fails at 8000 (6 > 5.94; 5 >
///   4.45). (b3) fails at 6000 on a window and at 10000 and above on the
///   `さんど` history case, whose expected surface is re-decided in #393's
///   fix (not a veto until then). Not measured on a shipping configuration,
///   so it gave no verdict: 8000 was held.
/// - 2026-12-03 (#375): 1021 selections, lost 34 / 9 / 4 / 2 / 0 at 4000 to
///   12000, on the shipping configuration after #393's fix. T = 8000, the
///   incumbent: (b1) 4 and (b1m) 9 within 10.21, and (b3) passes.
///
/// Re-run after a change that moves prices (such as the Mozc pin #273), when
/// a change to T is proposed, and re-check (b1m) every 200 new rank>0
/// selections. Selections later removed with Fn+Delete still count as
/// wanted, a bias of unknown size until deletions are logged (#394).
/// Changing the value fails the compile-time assert on the katakana /
/// number policy offsets (`converter::rewriter`), which then have to be
/// re-decided.
pub const DEFAULT_CANDIDATE_MAX_COST_GAP: i64 = 8000;

#[derive(Debug, Clone, Deserialize)]
pub struct CandidateSettings {
    pub nbest: usize,
    pub max_results: usize,
    #[serde(default = "default_candidate_max_cost_gap")]
    pub max_cost_gap: i64,
}

fn default_candidate_max_cost_gap() -> i64 {
    DEFAULT_CANDIDATE_MAX_COST_GAP
}

/// The container-level default fills an omitted field from `Default`, the same
/// value an omitted `[snippets]` table gets, so the two cannot disagree (#372).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SnippetSettings {
    /// Empty = the snippet mode is off.
    pub trigger: String,
    pub variables: HashMap<String, SnippetVariable>,
}

impl Default for SnippetSettings {
    fn default() -> Self {
        Self {
            trigger: "ctrl+shift+/".to_string(),
            variables: HashMap::new(),
        }
    }
}

/// Parsed trigger key descriptor for character-based matching.
#[derive(Debug, Clone)]
pub struct TriggerKey {
    pub char: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
}

/// Parse a trigger string like "ctrl+;" into a TriggerKey.
/// Format: optional modifiers separated by '+', final segment is the character.
///
/// The character is matched against `NSEvent.charactersIgnoringModifiers` on the
/// frontend, so it must correspond to the **base** (unshifted) key on the active
/// keyboard layout.  For example, on JIS keyboards `@` is a dedicated key, but on
/// US keyboards `@` requires Shift+2 and the base character is `2`.
fn parse_trigger_string(s: &str) -> Option<TriggerKey> {
    if s.is_empty() {
        return None;
    }

    let parts: Vec<&str> = s.split('+').collect();
    if parts.is_empty() {
        return None;
    }

    let char_part = parts.last()?.to_string();
    if char_part.is_empty() || char_part.chars().count() != 1 {
        return None;
    }

    let mut ctrl = false;
    let mut shift = false;
    let mut alt = false;
    let mut cmd = false;

    for &part in &parts[..parts.len() - 1] {
        match part.to_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "shift" => shift = true,
            "alt" | "option" | "opt" => alt = true,
            "cmd" | "command" | "super" => cmd = true,
            _ => return None, // unknown modifier
        }
    }

    Some(TriggerKey {
        char: char_part,
        ctrl,
        shift,
        alt,
        cmd,
    })
}

/// Parse and validate a settings file. Keys no setting reads are accepted and
/// reported through [`Settings::load_warnings`], never rejected — except inside
/// a `[snippets.variables.<name>]` entry, where they are dropped unreported
/// (see the body).
pub fn parse_settings_toml(toml_str: &str) -> Result<Settings, SettingsError> {
    // serde drops keys that no field reads without a word, so a retired
    // setting, a typo or a key from a newer version would quietly do nothing.
    // `serde_ignored` sees every key the derive skips, at any depth, from this
    // one call: the structs stay the only statement of what the file accepts,
    // and a section or nested table added later is covered without a list to
    // keep in step. The one blind spot is an internally tagged enum: serde
    // buffers it before picking the variant, so a stray key inside a
    // `[snippets.variables.<name>]` entry (`SnippetVariable`) is dropped
    // unreported. An ignored key never rejects the file — `init_custom` is
    // all-or-nothing, and one unread key must not revert every other custom
    // value to the defaults.
    let mut ignored = Vec::new();
    let mut s: Settings = serde_ignored::deserialize(toml::Deserializer::new(toml_str), |path| {
        ignored.push(format!(
            "{} is not a setting this version reads; it has no effect",
            toml_key_path(&path)
        ))
    })
    .map_err(|e| SettingsError::Parse(e.to_string()))?;
    validate(&s)?;
    let replaced = replace_unusable_values(&mut s);
    let (parsed, keymap_warnings) = parse_keymap(&s.keymap)?;
    s.keymap_parsed = parsed;
    s.load_warnings = ignored;
    s.load_warnings.extend(replaced);
    s.load_warnings.extend(keymap_warnings);
    Ok(s)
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

/// The one place the `[keymap]` table's rules are applied: which entry a key
/// code resolves to, and which sides of it are real remaps. Both the map the
/// engine reads and the report of what was dropped come out of this single
/// pass, so no reader has to re-apply either rule and arrive somewhere else.
fn parse_keymap(
    raw: &HashMap<String, Vec<String>>,
) -> Result<(BTreeMap<u16, KeyRemap>, Vec<String>), SettingsError> {
    // Iterate the raw table in sorted key order. It is a `HashMap` keyed on the
    // *string*, and several strings can name one key code (`10` / `010` / `+10`
    // all parse to 10), so without a fixed order which of them wins would change
    // between launches. Sorted, the smallest spelling wins, every time.
    let mut raw_keys: Vec<&String> = raw.keys().collect();
    raw_keys.sort_unstable();
    let mut parsed: BTreeMap<u16, KeyRemap> = BTreeMap::new();
    let mut spellings: BTreeMap<u16, Vec<&str>> = BTreeMap::new();
    let mut warnings = Vec::new();
    for key_str in raw_keys {
        let values = &raw[key_str];
        let key_code: u16 = key_str.parse().map_err(|_| SettingsError::InvalidValue {
            field: format!("keymap.{}", key_str),
            reason: "key_code must be a u16 integer".to_string(),
        })?;
        if values.len() != 2 {
            return Err(SettingsError::InvalidValue {
                field: format!("keymap.{}", key_str),
                reason: "value must be [\"normal\", \"shifted\"]".to_string(),
            });
        }
        let seen = spellings.entry(key_code).or_default();
        seen.push(key_str.as_str());
        if seen.len() > 1 {
            // A later spelling of a code that is already resolved. Its *sides*
            // are never consulted — which is why the empty-side rule below runs
            // only on the winner — but it has already been checked for
            // well-formedness above, like every other entry: whether the file
            // parses is not a question resolution order gets to answer.
            // Reported after the loop, once, naming the winner.
            continue;
        }
        // An empty mapping has nothing to insert, and the remap path would turn
        // it into a commit of "" — which inserts nothing yet still ends the
        // host's marked-text session (see `InputSession::
        // debug_assert_response_contract`). So it must not produce a remap: it
        // becomes `None` here, and that is the whole reason `keymap_get` can
        // report the side as unmapped.
        //
        // Ignored rather than rejected. This rule is newly tightened on a format
        // that already accepted such files, and `init_custom` is all-or-nothing
        // — refusing the file would revert every *other* custom value (costs,
        // history limits, snippet trigger, the working key mappings) to the
        // defaults over one bad entry — the disproportionate outcome CLAUDE.md's
        // 「オンディスク形式 (履歴 / user_dict / 設定) の変更は migration 必須」 is
        // about. Same treatment an unusable snippet body gets in
        // `SnippetStore::prefix_search`: drop what cannot be used, keep the
        // file, and say so. A *malformed* entry is a different question and
        // still rejects: this softens an empty value, not a broken file.
        let remap = KeyRemap {
            normal: usable_side(&values[0]),
            shifted: usable_side(&values[1]),
        };
        for (side, mapped) in [("normal", &remap.normal), ("shifted", &remap.shifted)] {
            if mapped.is_none() {
                warnings.push(format!(
                    "keymap.{key_str} {side} mapping is empty and will be ignored"
                ));
            }
        }
        parsed.insert(key_code, remap);
    }
    for (code, seen) in &spellings {
        if seen.len() > 1 {
            warnings.push(format!(
                "keymap has {} entries for key_code {code} ({}); only \"{}\" is used",
                seen.len(),
                seen.join(", "),
                seen[0],
            ));
        }
    }
    Ok((parsed, warnings))
}

/// The single definition of a usable mapping side. An empty one is not a remap
/// (see `parse_keymap`); expressing that as `None` at parse time is what lets
/// `keymap_get` stay a lookup instead of a search that can fall through.
fn usable_side(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

/// Expands `$apply!(section.field, args)` for every knob bounded by
/// [`MAX_COST_KNOB`]: the one list the lower check (`validate`) and the upper
/// one (`replace_unusable_values`) both read, so a knob cannot get only one.
macro_rules! for_each_cost_knob {
    ($apply:ident $(, $arg:expr)?) => {
        $apply!(cost.segment_penalty $(, $arg)?);
        $apply!(cost.mixed_script_bonus $(, $arg)?);
        $apply!(cost.katakana_penalty $(, $arg)?);
        $apply!(cost.pure_kanji_bonus $(, $arg)?);
        $apply!(cost.latin_penalty $(, $arg)?);
        $apply!(reranker.length_variance_weight $(, $arg)?);
        $apply!(reranker.te_form_kanji_penalty $(, $arg)?);
        $apply!(reranker.single_char_kanji_penalty $(, $arg)?);
        $apply!(history.boost_per_use $(, $arg)?);
        $apply!(history.max_boost $(, $arg)?);
    };
}

/// Replace the well-formed numbers the engine cannot use, and report each: a
/// value above its upper bound becomes the bound (nearer to what the file asks
/// for than the default is), and NaN, which is near nothing, the default.
///
/// Replaced rather than rejected for `parse_keymap`'s reason: these files
/// loaded before the bounds existed, and rejecting one would revert every
/// other custom value. This is the only place the bounds are applied, so the
/// readers of a setting need no check of their own.
///
/// Without a bound, because a large value does no harm: `max_results` (the
/// prediction scan stops at a fixed number of readings), `max_unigrams` /
/// `max_bigrams` (only compared with a count), `max_cost_gap` (`i64::MAX`
/// turns the bound off, and its arithmetic saturates).
fn replace_unusable_values(s: &mut Settings) -> Vec<String> {
    let mut warnings = Vec::new();
    macro_rules! at_most {
        ($section:ident . $field:ident, $max:expr) => {
            if s.$section.$field > $max {
                warnings.push(format!(
                    "{}.{} = {} is above the maximum; {} is used",
                    stringify!($section),
                    stringify!($field),
                    s.$section.$field,
                    $max,
                ));
                s.$section.$field = $max;
            }
        };
    }
    for_each_cost_knob!(at_most, MAX_COST_KNOB);
    at_most!(candidates.nbest, MAX_NBEST);
    if s.history.half_life_hours.is_nan() {
        warnings.push(format!(
            "history.half_life_hours is not a number; {DEFAULT_HALF_LIFE_HOURS} is used"
        ));
        s.history.half_life_hours = DEFAULT_HALF_LIFE_HOURS;
    }
    warnings
}

/// Reject the values that were never accepted (negative, zero where it means
/// nothing, a malformed trigger). A value newly found unusable goes to
/// [`replace_unusable_values`] instead.
fn validate(s: &Settings) -> Result<(), SettingsError> {
    macro_rules! check_non_negative {
        ($section:ident . $field:ident) => {
            if s.$section.$field < 0 {
                return Err(SettingsError::InvalidValue {
                    field: concat!(stringify!($section), ".", stringify!($field)).to_string(),
                    reason: "must be non-negative".to_string(),
                });
            }
        };
    }
    macro_rules! check_positive_usize {
        ($section:ident . $field:ident) => {
            if s.$section.$field == 0 {
                return Err(SettingsError::InvalidValue {
                    field: concat!(stringify!($section), ".", stringify!($field)).to_string(),
                    reason: "must be positive".to_string(),
                });
            }
        };
    }

    for_each_cost_knob!(check_non_negative);
    check_non_negative!(cost.unknown_word_cost);

    check_positive_usize!(history.max_unigrams);
    check_positive_usize!(history.max_bigrams);
    if s.history.half_life_hours <= 0.0 {
        return Err(SettingsError::InvalidValue {
            field: "history.half_life_hours".to_string(),
            reason: "must be positive".to_string(),
        });
    }

    check_positive_usize!(candidates.nbest);
    check_positive_usize!(candidates.max_results);
    check_non_negative!(candidates.max_cost_gap);

    // i16 range check for unknown_word_cost is enforced by the type itself

    // Validate snippet trigger (empty string intentionally disables)
    if !s.snippets.trigger.is_empty() && parse_trigger_string(&s.snippets.trigger).is_none() {
        return Err(SettingsError::InvalidValue {
            field: "snippets.trigger".to_string(),
            reason: "invalid trigger format (expected: [modifier+]...char)".to_string(),
        });
    }

    Ok(())
}

/// The shipped file with some keys' values replaced (test fixture).
#[cfg(test)]
pub(crate) fn default_with(changes: &[(&str, &str)]) -> String {
    let mut toml = DEFAULT_SETTINGS_TOML.to_string();
    for (key, value) in changes {
        let prefix = format!("{key} = ");
        let mut hits = 0;
        toml = toml
            .lines()
            .map(|l| {
                if l.starts_with(&prefix) {
                    hits += 1;
                    format!("{prefix}{value}\n")
                } else {
                    format!("{l}\n")
                }
            })
            .collect();
        assert_eq!(hits, 1, "{key} is in the shipped file once");
    }
    toml
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_default_toml() {
        let s = parse_settings_toml(DEFAULT_SETTINGS_TOML).unwrap();
        assert_eq!(s.cost.segment_penalty, 5000);
        assert_eq!(s.cost.mixed_script_bonus, 3000);
        assert_eq!(s.cost.katakana_penalty, 150);
        assert_eq!(s.cost.pure_kanji_bonus, 1000);
        assert_eq!(s.cost.latin_penalty, 20000);
        assert_eq!(s.cost.unknown_word_cost, 10000);
        assert_eq!(s.reranker.length_variance_weight, 1000);
        assert_eq!(s.reranker.te_form_kanji_penalty, 2000);
        assert_eq!(s.reranker.single_char_kanji_penalty, 0);
        // The shipped file and the consts (the serde defaults and
        // FeatureWeights::default) must not drift apart.
        assert_eq!(
            s.reranker.length_variance_weight,
            DEFAULT_LENGTH_VARIANCE_WEIGHT
        );
        assert_eq!(
            s.reranker.te_form_kanji_penalty,
            DEFAULT_TE_FORM_KANJI_PENALTY
        );
        assert_eq!(
            s.reranker.single_char_kanji_penalty,
            DEFAULT_SINGLE_CHAR_KANJI_PENALTY
        );
        assert_eq!(s.history.boost_per_use, 3000);
        assert_eq!(s.history.max_boost, 15000);
        assert_eq!(s.history.half_life_hours, DEFAULT_HALF_LIFE_HOURS);
        assert_eq!(s.history.max_unigrams, 10000);
        assert_eq!(s.history.max_bigrams, 10000);
        assert_eq!(s.candidates.nbest, 20);
        assert_eq!(s.candidates.max_results, 20);
        assert_eq!(s.candidates.max_cost_gap, DEFAULT_CANDIDATE_MAX_COST_GAP);
        // Snippet defaults
        assert_eq!(s.snippets.trigger, "ctrl+shift+/");
        let trigger = s.snippet_trigger().unwrap();
        assert_eq!(trigger.char, "/");
        assert!(trigger.ctrl);
        assert!(trigger.shift);
        assert!(!trigger.alt);
        assert!(!trigger.cmd);
        // Keymap defaults
        assert_eq!(s.keymap_get(10, false), Some("]"));
        assert_eq!(s.keymap_get(10, true), Some("}"));
        assert_eq!(s.keymap_get(93, false), Some("\\"));
        assert_eq!(s.keymap_get(93, true), Some("|"));
        assert_eq!(s.keymap_get(999, false), None);
    }

    #[test]
    fn parse_valid_custom_toml() {
        let toml = r#"
[cost]
segment_penalty = 1000
mixed_script_bonus = 500
katakana_penalty = 2000
pure_kanji_bonus = 200
latin_penalty = 10000
unknown_word_cost = 5000

[reranker]
length_variance_weight = 1000
structure_cost_filter = 2000

[history]
boost_per_use = 1500
max_boost = 8000
half_life_hours = 72.0
max_unigrams = 5000
max_bigrams = 5000

[candidates]
nbest = 10
max_results = 30
"#;
        let s = parse_settings_toml(toml).unwrap();
        assert_eq!(s.cost.segment_penalty, 1000);
        assert_eq!(s.candidates.nbest, 10);
        // A key an earlier version read: accepted, reported, never read.
        let warnings = s.load_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("reranker.structure_cost_filter"),
            "{warnings:?}"
        );
    }

    #[test]
    fn error_negative_penalty() {
        let toml = r#"
[cost]
segment_penalty = -1
mixed_script_bonus = 3000
katakana_penalty = 5000
pure_kanji_bonus = 1000
latin_penalty = 20000
unknown_word_cost = 10000

[reranker]
length_variance_weight = 2000

[history]
boost_per_use = 3000
max_boost = 15000
half_life_hours = 168.0
max_unigrams = 10000
max_bigrams = 10000

[candidates]
nbest = 5
max_results = 20
"#;
        let err = parse_settings_toml(toml).unwrap_err();
        assert!(matches!(err, SettingsError::InvalidValue { .. }));
        assert!(err.to_string().contains("cost.segment_penalty"));
    }

    #[test]
    fn error_zero_half_life() {
        let toml = r#"
[cost]
segment_penalty = 5000
mixed_script_bonus = 3000
katakana_penalty = 5000
pure_kanji_bonus = 1000
latin_penalty = 20000
unknown_word_cost = 10000

[reranker]
length_variance_weight = 2000

[history]
boost_per_use = 3000
max_boost = 15000
half_life_hours = 0.0
max_unigrams = 10000
max_bigrams = 10000

[candidates]
nbest = 5
max_results = 20
"#;
        let err = parse_settings_toml(toml).unwrap_err();
        assert!(err.to_string().contains("half_life_hours"));
    }

    #[test]
    fn error_zero_nbest() {
        let toml = r#"
[cost]
segment_penalty = 5000
mixed_script_bonus = 3000
katakana_penalty = 5000
pure_kanji_bonus = 1000
latin_penalty = 20000
unknown_word_cost = 10000

[reranker]
length_variance_weight = 2000

[history]
boost_per_use = 3000
max_boost = 15000
half_life_hours = 168.0
max_unigrams = 10000
max_bigrams = 10000

[candidates]
nbest = 0
max_results = 20
"#;
        let err = parse_settings_toml(toml).unwrap_err();
        assert!(err.to_string().contains("candidates.nbest"));
    }

    #[test]
    fn max_cost_gap_defaults_when_omitted_and_rejects_negative() {
        // The shipped file without the key: a settings.toml written before
        // the key existed.
        let base: String = DEFAULT_SETTINGS_TOML
            .lines()
            .filter(|l| !l.starts_with("max_cost_gap"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(DEFAULT_SETTINGS_TOML.contains("\nmax_cost_gap = "));
        assert!(
            !base.contains("\nmax_cost_gap = "),
            "fixture: the key was removed"
        );
        let s = parse_settings_toml(&base).unwrap();
        assert_eq!(s.candidates.max_cost_gap, DEFAULT_CANDIDATE_MAX_COST_GAP);
        let with = |value: &str| {
            base.replacen(
                "max_results = 20\n",
                &format!("max_results = 20\nmax_cost_gap = {value}\n"),
                1,
            )
        };
        let s = parse_settings_toml(&with("12000")).unwrap();
        assert_eq!(s.candidates.max_cost_gap, 12000);
        let err = parse_settings_toml(&with("-1")).unwrap_err();
        assert!(err.to_string().contains("candidates.max_cost_gap"));
    }

    #[test]
    fn values_above_a_bound_are_clamped_and_reported() {
        type Get = fn(&Settings) -> i64;
        let knobs: [(&str, i64, Get); 11] = [
            ("cost.segment_penalty", MAX_COST_KNOB, |s| {
                s.cost.segment_penalty
            }),
            ("cost.mixed_script_bonus", MAX_COST_KNOB, |s| {
                s.cost.mixed_script_bonus
            }),
            ("cost.katakana_penalty", MAX_COST_KNOB, |s| {
                s.cost.katakana_penalty
            }),
            ("cost.pure_kanji_bonus", MAX_COST_KNOB, |s| {
                s.cost.pure_kanji_bonus
            }),
            ("cost.latin_penalty", MAX_COST_KNOB, |s| {
                s.cost.latin_penalty
            }),
            ("reranker.length_variance_weight", MAX_COST_KNOB, |s| {
                s.reranker.length_variance_weight
            }),
            ("reranker.te_form_kanji_penalty", MAX_COST_KNOB, |s| {
                s.reranker.te_form_kanji_penalty
            }),
            ("reranker.single_char_kanji_penalty", MAX_COST_KNOB, |s| {
                s.reranker.single_char_kanji_penalty
            }),
            ("history.boost_per_use", MAX_COST_KNOB, |s| {
                s.history.boost_per_use
            }),
            ("history.max_boost", MAX_COST_KNOB, |s| s.history.max_boost),
            ("candidates.nbest", MAX_NBEST as i64, |s| {
                s.candidates.nbest as i64
            }),
        ];
        for (name, max, get) in knobs {
            let key = name.split_once('.').unwrap().1;
            let s = parse_settings_toml(&default_with(&[(key, &max.to_string())])).unwrap();
            assert_eq!(get(&s), max, "{name}: the bound itself is usable");
            assert_eq!(s.load_warnings(), &[] as &[String], "{name}");
            for value in [max + 1, i64::MAX] {
                let s = parse_settings_toml(&default_with(&[(key, &value.to_string())])).unwrap();
                assert_eq!(get(&s), max, "{name} = {value}");
                assert_eq!(
                    s.load_warnings(),
                    [format!(
                        "{name} = {value} is above the maximum; {max} is used"
                    )]
                );
                // The rest of the file is kept.
                assert_eq!(s.keymap_get(10, false), Some("]"));
            }
        }
    }

    #[test]
    fn large_values_without_a_bound_are_kept() {
        for key in ["max_results", "max_unigrams", "max_bigrams", "max_cost_gap"] {
            let s = parse_settings_toml(&default_with(&[(key, &i64::MAX.to_string())])).unwrap();
            let kept = [
                s.candidates.max_results as i64,
                s.history.max_unigrams as i64,
                s.history.max_bigrams as i64,
                s.candidates.max_cost_gap,
            ];
            assert_eq!(kept.iter().filter(|v| **v == i64::MAX).count(), 1, "{key}");
            assert_eq!(s.load_warnings(), &[] as &[String], "{key}");
        }
    }

    #[test]
    fn half_life_nan_is_replaced_and_inf_is_kept() {
        for nan in ["nan", "+nan", "-nan"] {
            let s = parse_settings_toml(&default_with(&[("half_life_hours", nan)])).unwrap();
            assert_eq!(s.history.half_life_hours, DEFAULT_HALF_LIFE_HOURS);
            assert_eq!(
                s.load_warnings(),
                ["history.half_life_hours is not a number; 168 is used"]
            );
        }
        let s = parse_settings_toml(&default_with(&[("half_life_hours", "inf")])).unwrap();
        assert_eq!(s.history.half_life_hours, f64::INFINITY);
        assert_eq!(s.load_warnings(), &[] as &[String]);
        assert!(parse_settings_toml(&default_with(&[("half_life_hours", "-inf")])).is_err());
    }

    #[test]
    fn unknown_word_cost_outside_its_type_rejects_the_file() {
        // Never accepted, so not one of the replaced values.
        let parse = |v: &str| parse_settings_toml(&default_with(&[("unknown_word_cost", v)]));
        assert_eq!(parse("32767").unwrap().cost.unknown_word_cost, i16::MAX);
        assert!(matches!(parse("32768"), Err(SettingsError::Parse(_))));
    }

    #[test]
    fn snippet_trigger_defaults_with_or_without_the_table() {
        let trigger = "trigger = \"ctrl+shift+/\"\n";
        let table = format!("[snippets]\n{trigger}");
        assert!(DEFAULT_SETTINGS_TOML.contains(&table), "fixture");
        let parse = |to: &str| {
            parse_settings_toml(&DEFAULT_SETTINGS_TOML.replace(&table, to))
                .unwrap()
                .snippets
                .trigger
        };
        assert_eq!(parse(""), "ctrl+shift+/", "no table");
        assert_eq!(parse("[snippets]\n"), "ctrl+shift+/", "table, no trigger");
        assert_eq!(parse("[snippets]\ntrigger = \"\"\n"), "", "turned off");
    }

    #[test]
    fn reranker_penalties_default_when_omitted() {
        // A settings.toml exported before these keys existed.
        let keys = ["te_form_kanji_penalty", "single_char_kanji_penalty"];
        let base: String = DEFAULT_SETTINGS_TOML
            .lines()
            .filter(|l| !keys.iter().any(|k| l.starts_with(k)))
            .map(|l| format!("{l}\n"))
            .collect();
        for k in keys {
            assert!(DEFAULT_SETTINGS_TOML.contains(&format!("\n{k} = ")));
            assert!(
                !base.contains(&format!("\n{k} = ")),
                "fixture: {k} was removed"
            );
        }
        let s = parse_settings_toml(&base).unwrap();
        assert_eq!(
            s.reranker.te_form_kanji_penalty,
            DEFAULT_TE_FORM_KANJI_PENALTY
        );
        assert_eq!(
            s.reranker.single_char_kanji_penalty,
            DEFAULT_SINGLE_CHAR_KANJI_PENALTY
        );
    }

    #[test]
    fn keymap_omitted_is_empty() {
        let toml = r#"
[cost]
segment_penalty = 5000
mixed_script_bonus = 3000
katakana_penalty = 5000
pure_kanji_bonus = 1000
latin_penalty = 20000
unknown_word_cost = 10000

[reranker]
length_variance_weight = 2000

[history]
boost_per_use = 3000
max_boost = 15000
half_life_hours = 168.0
max_unigrams = 10000
max_bigrams = 10000

[candidates]
nbest = 5
max_results = 20
"#;
        let s = parse_settings_toml(toml).unwrap();
        assert_eq!(s.keymap_get(10, false), None);
        assert_eq!(s.keymap_get(93, false), None);
    }

    #[test]
    fn error_keymap_invalid_key_code() {
        let toml = r#"
[cost]
segment_penalty = 5000
mixed_script_bonus = 3000
katakana_penalty = 5000
pure_kanji_bonus = 1000
latin_penalty = 20000
unknown_word_cost = 10000

[reranker]
length_variance_weight = 2000

[history]
boost_per_use = 3000
max_boost = 15000
half_life_hours = 168.0
max_unigrams = 10000
max_bigrams = 10000

[candidates]
nbest = 5
max_results = 20

[keymap]
abc = ["]", "}"]
"#;
        let err = parse_settings_toml(toml).unwrap_err();
        assert!(err.to_string().contains("keymap.abc"));
    }

    /// Minimal valid settings TOML ending at an open `[keymap]` table, so a test
    /// can append the entries it wants to exercise.
    const KEYMAP_TEST_BASE: &str = r#"
[cost]
segment_penalty = 5000
mixed_script_bonus = 3000
katakana_penalty = 5000
pure_kanji_bonus = 1000
latin_penalty = 20000
unknown_word_cost = 10000

[reranker]
length_variance_weight = 2000

[history]
boost_per_use = 3000
max_boost = 15000
half_life_hours = 168.0
max_unigrams = 10000
max_bigrams = 10000

[candidates]
nbest = 5
max_results = 20

[keymap]
"#;

    #[test]
    fn keymap_empty_mapping_is_unmapped_not_a_load_error() {
        // An empty mapping would reach the session as `Remapped { text: "" }`
        // and be committed as "", which inserts nothing but still ends the
        // host's marked-text session — so it must not produce a remap. It must
        // also not take the file down: `init_custom` is all-or-nothing, so
        // rejecting would revert every other custom value to the defaults over
        // one bad entry, on a format that already accepted such files.
        let base = KEYMAP_TEST_BASE;
        // (entry, expected normal, expected shifted)
        let cases = [
            ("10 = [\"\", \"}\"]", None, Some("}")),
            ("10 = [\"]\", \"\"]", Some("]"), None),
            ("10 = [\"\", \"\"]", None, None),
        ];
        for (entry, normal, shifted) in cases {
            let s = parse_settings_toml(&format!("{base}{entry}\n"))
                .unwrap_or_else(|e| panic!("{entry:?} must still load, got {e}"));
            assert_eq!(s.keymap_get(10, false), normal, "normal side of {entry:?}");
            assert_eq!(s.keymap_get(10, true), shifted, "shifted side of {entry:?}");
            // The rest of the file survives — that is the point of not rejecting.
            assert_eq!(s.candidates.nbest, 5);
            // ...and the drop is reportable rather than silent.
            assert!(
                s.load_warnings().iter().any(|w| w.contains("empty")),
                "{entry:?} should warn about the empty side",
            );
        }
    }

    #[test]
    fn keymap_duplicate_key_codes_resolve_deterministically() {
        // The raw table is keyed on the *string*, and `u16::from_str` accepts
        // `10`, `010` and `+10` alike — so these are three distinct entries for
        // one key code. Which one wins used to depend on `HashMap` iteration
        // order, i.e. it could differ between launches for an unchanged file.
        let base = KEYMAP_TEST_BASE;
        let toml =
            format!("{base}10 = [\"a\", \"A\"]\n010 = [\"b\", \"B\"]\n\"+10\" = [\"c\", \"C\"]\n");

        let first = parse_settings_toml(&toml).unwrap();
        assert_eq!(
            first.keymap_get(10, false),
            Some("c"),
            "\"+10\" sorts first"
        );
        assert_eq!(first.keymap_get(10, true), Some("C"));

        // Stable across repeated parses of the same input.
        for _ in 0..8 {
            let s = parse_settings_toml(&toml).unwrap();
            assert_eq!(s.keymap_get(10, false), first.keymap_get(10, false));
            assert_eq!(s.keymap_get(10, true), first.keymap_get(10, true));
        }

        let warnings = first.load_warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("3 entries for key_code 10")),
            "the shadowing must be reported, got {warnings:?}",
        );
    }

    #[test]
    fn keymap_empty_side_of_the_winning_entry_stays_unmapped() {
        // The two rules meet here. `"+10"` sorts first, so it is the entry that
        // resolves key code 10 — including its empty normal side, which means
        // "not remapped". The shadowed `10 = ["b", "B"]` must not supply a
        // normal mapping in its place: `load_warnings` says only `"+10"` is
        // used, and `keymap_get` has to be describing that same file.
        let base = KEYMAP_TEST_BASE;
        let toml = format!("{base}\"+10\" = [\"\", \"A\"]\n10 = [\"b\", \"B\"]\n");
        let s = parse_settings_toml(&toml).unwrap();

        assert_eq!(
            s.keymap_get(10, false),
            None,
            "the winner's empty side must not fall through to the shadowed entry",
        );
        assert_eq!(
            s.keymap_get(10, true),
            Some("A"),
            "the winner supplies the side it does map",
        );

        let warnings = s.load_warnings();
        assert!(
            warnings.iter().any(|w| w.contains("only \"+10\" is used")),
            "the shadowing must name the winner, got {warnings:?}",
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("keymap.+10 normal mapping is empty")),
            "the dropped side must be reported against the entry that owns it, got {warnings:?}",
        );
        // The shadowed entry is not read at all, so it produces no side report.
        assert!(
            !warnings.iter().any(|w| w.contains("keymap.10 ")),
            "a shadowed entry's sides are never consulted, got {warnings:?}",
        );
    }

    #[test]
    fn parse_trigger_basic() {
        let t = parse_trigger_string("ctrl+;").unwrap();
        assert_eq!(t.char, ";");
        assert!(t.ctrl);
        assert!(!t.shift);
        assert!(!t.alt);
        assert!(!t.cmd);
    }

    #[test]
    fn parse_trigger_multiple_modifiers() {
        let t = parse_trigger_string("ctrl+shift+@").unwrap();
        assert_eq!(t.char, "@");
        assert!(t.ctrl);
        assert!(t.shift);
    }

    #[test]
    fn parse_trigger_single_char() {
        let t = parse_trigger_string(";").unwrap();
        assert_eq!(t.char, ";");
        assert!(!t.ctrl);
        assert!(!t.shift);
        assert!(!t.alt);
        assert!(!t.cmd);
    }

    #[test]
    fn parse_trigger_alias_modifiers() {
        let t = parse_trigger_string("option+command+a").unwrap();
        assert_eq!(t.char, "a");
        assert!(t.alt);
        assert!(t.cmd);
        assert!(!t.ctrl);
    }

    #[test]
    fn parse_trigger_empty_returns_none() {
        assert!(parse_trigger_string("").is_none());
    }

    #[test]
    fn parse_trigger_trailing_plus_returns_none() {
        // "ctrl+" splits into ["ctrl", ""] — empty char part
        assert!(parse_trigger_string("ctrl+").is_none());
    }

    #[test]
    fn parse_trigger_unknown_modifier_returns_none() {
        assert!(parse_trigger_string("meta+;").is_none());
    }

    #[test]
    fn parse_trigger_multi_char_returns_none() {
        assert!(parse_trigger_string("ctrl+enter").is_none());
        assert!(parse_trigger_string("ab").is_none());
    }

    #[test]
    fn error_invalid_toml() {
        let err = parse_settings_toml("not valid toml {{{").unwrap_err();
        assert!(matches!(err, SettingsError::Parse(_)));
    }

    #[test]
    fn error_missing_section() {
        let toml = r#"
[cost]
segment_penalty = 5000
mixed_script_bonus = 3000
katakana_penalty = 5000
pure_kanji_bonus = 1000
latin_penalty = 20000
unknown_word_cost = 10000
"#;
        let err = parse_settings_toml(toml).unwrap_err();
        assert!(matches!(err, SettingsError::Parse(_)));
    }

    #[test]
    fn unknown_keys_warn_and_do_not_reject() {
        // One key no field reads in every table, top level and an unknown
        // table included — none of them may take the file down, each must be
        // named the way the file spells it, and the real fields around them
        // keep their values. The keymap's own drop lands in the same list: one
        // report over the FFI, which the frontend, dictool and lextool read.
        let toml = r#"
stray = "top level"
"reranker.length_variance_weight" = 500
"a b" = 1

[cost]
segment_penalty = 1000
mixed_script_bonus = 500
katakana_penalty = 2000
pure_kanji_bonus = 200
latin_penalty = 10000
unknown_word_cost = 5000
segment_penalti = 7

[reranker]
length_variance_weight = 1500
retired_weight = "abc"

[history]
boost_per_use = 1500
max_boost = 8000
half_life_hours = 72.0
max_unigrams = 5000
max_bigrams = 5000
decay = 0.5

[candidates]
nbest = 10
max_results = 30
max_cost_gap = 6000
paging = [1, 2]

[snippets]
trigger = "ctrl+;"
colour = true

[snippets.variables.today]
type = "date"
format = "%Y-%m-%d"
timezone = "UTC"

[future]
anything = 1

[keymap]
10 = ["", "}"]
"#;
        let s = parse_settings_toml(toml).unwrap();
        assert_eq!(s.cost.segment_penalty, 1000);
        assert_eq!(s.cost.unknown_word_cost, 5000);
        assert!((s.history.half_life_hours - 72.0).abs() < f64::EPSILON);
        // Beside an unread key, the section's real fields keep their values
        // (1500 is neither the shipped 1000 nor the quoted decoy 500).
        assert_eq!(s.reranker.length_variance_weight, 1500);
        assert_eq!(s.history.max_unigrams, 5000);
        assert_eq!(s.candidates.max_cost_gap, 6000);
        assert_eq!(s.snippets.trigger, "ctrl+;");
        assert!(s.snippets.variables.contains_key("today"));
        assert_eq!(s.keymap_get(10, true), Some("}"));
        assert_eq!(s.keymap_get(10, false), None);

        let warnings = s.load_warnings();
        let unread = [
            "stray",
            r#""reranker.length_variance_weight""#,
            r#""a b""#,
            "cost.segment_penalti",
            "reranker.retired_weight",
            "history.decay",
            "candidates.paging",
            "snippets.colour",
            "future",
        ];
        assert_eq!(warnings.len(), unread.len() + 1, "{warnings:?}");
        for (warning, name) in warnings.iter().zip(unread) {
            assert_eq!(
                warning,
                &format!("{name} is not a setting this version reads; it has no effect")
            );
        }
        assert!(warnings[unread.len()].contains("empty"), "{warnings:?}");
        // The documented blind spot (`parse_settings_toml`): `timezone` inside
        // the tagged `SnippetVariable` entry is dropped unreported. Pinned so
        // that a serde or representation change that closes it — or turns it
        // into a rejection — shows up here and SPEC gets updated.
        assert!(!warnings.iter().any(|w| w.contains("timezone")));
    }

    #[test]
    fn default_toml_has_no_load_warnings() {
        // The shipped defaults (also what `settings-export` writes) must not
        // carry a key the struct no longer reads.
        let s = parse_settings_toml(DEFAULT_SETTINGS_TOML).unwrap();
        assert_eq!(s.load_warnings(), &[] as &[String]);
    }
}
