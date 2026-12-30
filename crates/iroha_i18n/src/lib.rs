//! Internationalization helpers shared across Iroha components.
use norito::json;
use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, OnceLock},
};

macro_rules! language_catalog {
    ($(
        $variant:ident => {
            tag: $tag:literal $(| $alias:literal)*,
            file: $file:expr $(,)?
        }
    ),+ $(,)?) => {
        /// Supported languages across the Iroha toolchain.
        #[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
        pub enum Language {
            $(
                #[doc = concat!("Translation bundle for language tag `", $tag, "`.")]
                $variant,
            )+
        }
        impl Language {
            /// Ordered list of all supported languages.
            pub const ALL: &'static [Language] = &[
                $( Language::$variant, )+
            ];
            /// Canonical language tag used in translation bundles.
            pub const fn tag(self) -> &'static str {
                match self {
                    $( Language::$variant => $tag, )+
                }
            }
            fn from_language_code(code: &str) -> Option<Self> {
                match code {
                    $( $tag $(| $alias)* => Some(Self::$variant), )+
                    _ => None,
                }
            }
            #[cfg(test)]
            const fn file_stem(self) -> &'static str {
                match self {
                    $( Language::$variant => $file, )+
                }
            }
            const fn cli_asset(self) -> &'static str {
                match self {
                    $( Language::$variant => include_str!(concat!("lang/cli/", $file, ".json")), )+
                }
            }
            const fn daemon_asset(self) -> &'static str {
                match self {
                    $( Language::$variant => include_str!(concat!("lang/daemon/", $file, ".json")), )+
                }
            }
        }
    };
}
language_catalog! {
    English => { tag: "en", file: "en" },
    Japanese => { tag: "ja", file: "ja" },
    SimplifiedChinese => { tag: "zh-hans" | "zhhans", file: "zh-Hans" },
    TraditionalChinese => { tag: "zh-hant" | "zhhant", file: "zh-Hant" },
    Thai => { tag: "th", file: "th" },
    Khmer => { tag: "km", file: "km" },
    Vietnamese => { tag: "vi", file: "vi" },
    Korean => { tag: "ko", file: "ko" },
    Arabic => { tag: "ar", file: "ar" },
    Hebrew => { tag: "he" | "iw", file: "he" },
    Russian => { tag: "ru", file: "ru" },
    Burmese => { tag: "my" | "bur", file: "my" },
    Hindi => { tag: "hi", file: "hi" },
    Urdu => { tag: "ur", file: "ur" },
    Sinhala => { tag: "si" | "sin", file: "si" },
    Tamil => { tag: "ta", file: "ta" },
    French => { tag: "fr", file: "fr" },
    Ukrainian => { tag: "uk", file: "uk" },
    Polish => { tag: "pl", file: "pl" },
    Swedish => { tag: "sv", file: "sv" },
    German => { tag: "de", file: "de" },
    Italian => { tag: "it", file: "it" },
    Serbian => { tag: "sr", file: "sr" },
    Turkish => { tag: "tr", file: "tr" },
    Armenian => { tag: "hy", file: "hy" },
    Amharic => { tag: "am", file: "am" },
    Spanish => { tag: "es", file: "es" },
    Farsi => { tag: "fa" | "ir" | "per" | "prs", file: "fa" },
    OldAkkadian => { tag: "akk", file: "akk" },
    Quechua => { tag: "qu", file: "qu" },
    Aymara => { tag: "ay", file: "ay" },
    Bengali => { tag: "bn", file: "bn" },
    Portuguese => { tag: "pt" | "ptbr", file: "pt" },
    Dutch => { tag: "nl", file: "nl" },
    Danish => { tag: "da", file: "da" },
    Norse => { tag: "non" | "no" | "nn" | "nb", file: "non" },
    Finnish => { tag: "fi", file: "fi" },
    Estonian => { tag: "et", file: "et" },
    Latvian => { tag: "lv", file: "lv" },
    Hungarian => { tag: "hu", file: "hu" },
    Czech => { tag: "cs", file: "cs" },
    Lao => { tag: "lo", file: "lo" },
    Indonesian => { tag: "id" | "in", file: "id" },
    Pijin => { tag: "pis", file: "pis" },
    Divehi => { tag: "dv", file: "dv" },
    Punjabi => { tag: "pa", file: "pa" },
    Sindhi => { tag: "sd", file: "sd" },
    Pashto => { tag: "ps" | "pus", file: "ps" },
    Balochi => { tag: "bal", file: "bal" },
    Saraiki => { tag: "skr" | "sa" | "sar", file: "skr" },
    Brahui => { tag: "brh", file: "brh" },
    Kashmiri => { tag: "ks", file: "ks" },
    Nepali => { tag: "ne", file: "ne" },
    Tibetan => { tag: "bo", file: "bo" },
    Swahili => { tag: "sw", file: "sw" },
    Hausa => { tag: "ha", file: "ha" },
    Yoruba => { tag: "yo", file: "yo" },
    Oromo => { tag: "om" | "orm", file: "om" },
    Igbo => { tag: "ig", file: "ig" },
    Zulu => { tag: "zu", file: "zu" },
    Shona => { tag: "sn", file: "sn" },
    Somali => { tag: "so", file: "so" },
    Afrikaans => { tag: "af", file: "af" },
    Kazakh => { tag: "kk", file: "kk" },
    Bashkir => { tag: "ba", file: "ba" },
    Tatar => { tag: "tt", file: "tt" },
    Greek => { tag: "el", file: "el" },
    Dzongkha => { tag: "dz", file: "dz" },
    Mongolian => { tag: "mn", file: "mn" },
    Javanese => { tag: "jv", file: "jv" },
    Sundanese => { tag: "su", file: "su" },
    Madurese => { tag: "mad", file: "mad" },
    Minangkabau => { tag: "min", file: "min" },
    Balinese => { tag: "ban", file: "ban" },
    AncientEgyptianHieroglyph => { tag: "egy", file: "egy" },
    Manchurian => { tag: "mnc", file: "mnc" },
}
/// Translation bundle identifier. Different executables ship distinct key sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bundle {
    /// CLI messages and diagnostics.
    Cli,
    /// Daemon/server messages.
    Daemon,
}
type TranslationMap = HashMap<String, String>;

impl Bundle {
    fn translations(self, language: Language) -> Arc<TranslationMap> {
        // Language and ALL are generated in the same order by language_catalog!.
        type Cache = [OnceLock<Arc<TranslationMap>>; Language::ALL.len()];
        static CLI: Cache = [const { OnceLock::new() }; Language::ALL.len()];
        static DAEMON: Cache = [const { OnceLock::new() }; Language::ALL.len()];
        let (cache, asset) = match self {
            Self::Cli => (&CLI, language.cli_asset()),
            Self::Daemon => (&DAEMON, language.daemon_asset()),
        };
        cache[language as usize]
            .get_or_init(|| {
                let map = json::from_str(asset).unwrap_or_else(|err| {
                    panic!("invalid JSON for {} ({language:?}): {err}", self.name())
                });
                Arc::new(map)
            })
            .clone()
    }
    const fn name(self) -> &'static str {
        match self {
            Bundle::Cli => "cli",
            Bundle::Daemon => "daemon",
        }
    }
}
/// Resolve the most appropriate [`Language`] given optional overrides and locale environment.
pub fn detect_language(lang_override: Option<&str>) -> Language {
    detect_language_from_provider(lang_override, |key| std::env::var(key).ok())
}
fn detect_language_from_provider<F>(lang_override: Option<&str>, mut get_var: F) -> Language
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(lang) = lang_override.and_then(Language::from_locale) {
        return lang;
    }
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(val) = get_var(var)
            && let Some(lang) = Language::from_locale(&val)
        {
            return lang;
        }
    }
    Language::English
}
impl Language {
    /// Resolve a language from a locale string (BCP47 or glibc-style).
    pub fn from_locale(raw: &str) -> Option<Self> {
        let base = raw.trim().split('.').next()?.to_ascii_lowercase();
        let mut parts = base.split(['-', '_']).filter(|part| !part.is_empty());
        match parts.next()? {
            // A traditional script or region takes precedence over other markers.
            "zh" if parts.any(|part| matches!(part, "hant" | "tw" | "hk" | "mo")) => {
                Some(Self::TraditionalChinese)
            }
            "zh" => Some(Self::SimplifiedChinese),
            code => Self::from_language_code(code),
        }
    }

    /// Parse a language tag using the same rules as [`Self::from_locale`].
    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::from_locale(tag)
    }
}
const FIRST_STRONG_ISOLATE: &str = "\u{2068}";
const RIGHT_TO_LEFT_ISOLATE: &str = "\u{2067}";
const POP_DIRECTIONAL_ISOLATE: &str = "\u{2069}";
/// Determine whether the provided language is right-to-left.
pub const fn is_rtl_language(language: Language) -> bool {
    matches!(
        language,
        Language::Arabic | Language::Hebrew | Language::Farsi | Language::Urdu | Language::Divehi
    )
}
/// Wrap dynamic text so that it renders correctly in right-to-left locales.
pub fn wrap_placeholder(language: Language, value: &str) -> Cow<'_, str> {
    if is_rtl_language(language) {
        Cow::Owned(format!(
            "{FIRST_STRONG_ISOLATE}{value}{POP_DIRECTIONAL_ISOLATE}"
        ))
    } else {
        Cow::Borrowed(value)
    }
}

/// Localizer provides read-only access to translation strings.
#[derive(Clone)]
pub struct Localizer {
    language: Language,
    translations: Arc<TranslationMap>,
    default_translations: Arc<TranslationMap>,
}
impl Localizer {
    /// Load the requested translations and English fallback once per bundle.
    pub fn new(bundle: Bundle, language: Language) -> Self {
        Self {
            language,
            translations: bundle.translations(language),
            default_translations: bundle.translations(Language::English),
        }
    }
    /// Resolve the active language.
    pub const fn language(&self) -> Language {
        self.language
    }
    fn lookup(&self, key: &str) -> String {
        self.translations
            .get(key)
            .or_else(|| self.default_translations.get(key))
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    }
    fn wrap_directionality(&self, text: String) -> String {
        if is_rtl_language(self.language) {
            format!("{RIGHT_TO_LEFT_ISOLATE}{text}{POP_DIRECTIONAL_ISOLATE}")
        } else {
            text
        }
    }
    /// Fetch a localized string for the given key.
    ///
    /// When the key is missing in the active language, the English translation is used as the
    /// default. If the key is absent there as well, the key itself is returned.
    pub fn t(&self, key: &str) -> String {
        let text = self.lookup(key);
        self.wrap_directionality(text)
    }
    /// Fetch a localized string and replace `{placeholder}` markers with provided values.
    ///
    /// Placeholders are wrapped with directionality isolates for RTL languages.
    pub fn t_with(&self, key: &str, replacements: &[(&str, &str)]) -> String {
        let mut text = self.lookup(key);
        for (placeholder, value) in replacements {
            let marker = format!("{{{placeholder}}}");
            if text.contains(&marker) {
                let wrapped = wrap_placeholder(self.language, value);
                text = text.replace(&marker, wrapped.as_ref());
            }
        }
        self.wrap_directionality(text)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, fs, path::Path};
    fn expected_file_stems() -> BTreeSet<String> {
        Language::ALL
            .iter()
            .map(|language| language.file_stem().to_string())
            .collect()
    }
    fn directory_file_stems(relative: &str) -> BTreeSet<String> {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
        fs::read_dir(&base)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", base.display()))
            .filter_map(|entry| {
                let entry = entry.expect("directory entry");
                let path = entry.path();
                (path.extension().and_then(|ext| ext.to_str()) == Some("json")).then(|| {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or_else(|| panic!("non-UTF8 file name in {}", base.display()))
                        .to_string()
                })
            })
            .collect()
    }
    #[test]
    fn cli_languages_match_translation_files() {
        let expected = expected_file_stems();
        let actual = directory_file_stems("src/lang/cli");
        assert_eq!(
            actual, expected,
            "CLI translation files must match Language::ALL entries"
        );
    }
    #[test]
    fn daemon_languages_match_translation_files() {
        let expected = expected_file_stems();
        let actual = directory_file_stems("src/lang/daemon");
        assert_eq!(
            actual, expected,
            "Daemon translation files must match Language::ALL entries"
        );
    }
    #[test]
    fn detects_override_language() {
        let language = detect_language_from_provider(Some("ru"), |_| None);
        assert_eq!(language, Language::Russian);
    }
    #[test]
    fn detects_from_env_with_region() {
        let language = detect_language_from_provider(None, |key| match key {
            "LC_ALL" => Some("pt_BR.UTF-8".to_string()),
            _ => None,
        });
        assert_eq!(language, Language::Portuguese);
    }
    #[test]
    fn defaults_to_english() {
        let language = detect_language_from_provider(None, |_| None);
        assert_eq!(language, Language::English);
    }
    #[test]
    fn catalog_tags_and_file_names_resolve_to_their_language() {
        for &language in Language::ALL {
            assert_eq!(Language::from_tag(language.tag()), Some(language));
            assert_eq!(Language::from_locale(language.file_stem()), Some(language));
        }
    }
    #[test]
    fn tags_and_locales_share_normalization_and_region_rules() {
        use Language::*;
        for (input, expected) in [
            (" --JA__jp.UTF-8 ", Japanese),
            ("iw", Hebrew),
            ("bur", Burmese),
            ("sin", Sinhala),
            ("ir", Farsi),
            ("per", Farsi),
            ("prs", Farsi),
            ("no", Norse),
            ("nn", Norse),
            ("nb", Norse),
            ("in", Indonesian),
            ("pus", Pashto),
            ("sa", Saraiki),
            ("sar", Saraiki),
            ("orm", Oromo),
            ("zh", SimplifiedChinese),
            ("zh_CN.HK", SimplifiedChinese),
            ("zhhans", SimplifiedChinese),
            ("zhhant", TraditionalChinese),
            ("zh-Hans_TW", TraditionalChinese),
            ("zh_SG-hAnT", TraditionalChinese),
            ("zh-HK", TraditionalChinese),
            ("zh_MO", TraditionalChinese),
        ] {
            assert_eq!(Language::from_tag(input), Some(expected), "{input}");
            assert_eq!(Language::from_locale(input), Some(expected), "{input}");
        }
        for input in ["", "  ", "-_.UTF-8", "unknown", "C.UTF-8"] {
            assert_eq!(Language::from_tag(input), None, "{input}");
            assert_eq!(Language::from_locale(input), None, "{input}");
        }
    }
    #[test]
    fn loads_cli_translation() {
        let loc = Localizer::new(Bundle::Cli, Language::English);
        assert_eq!(loc.t("info.started"), "CLI started");
    }
    #[test]
    fn loads_daemon_translation() {
        let loc = Localizer::new(Bundle::Daemon, Language::English);
        assert_eq!(loc.t("info.welcome"), "Welcome to Hyperledger Iroha!");
    }
    #[test]
    fn translations_are_cached_by_bundle_and_language() {
        let cli = Bundle::Cli.translations(Language::Japanese);
        let again = Bundle::Cli.translations(Language::Japanese);
        let daemon = Bundle::Daemon.translations(Language::Japanese);
        let english = Bundle::Cli.translations(Language::English);
        assert!(Arc::ptr_eq(&cli, &again));
        assert_ne!(cli["info.started"], english["info.started"]);
        assert!(daemon.contains_key("info.welcome"));
        assert!(!cli.contains_key("info.welcome"));
    }
    #[test]
    fn recognizes_portuguese_aliases() {
        for tag in ["pt", "ptbr", "pt_br"] {
            let language = Language::from_tag(tag);
            assert_eq!(
                language,
                Some(Language::Portuguese),
                "expected `{tag}` to map to Portuguese"
            );
        }
    }
    #[test]
    fn wrap_placeholder_handles_rtl_languages() {
        let arabic = wrap_placeholder(Language::Arabic, "IVM");
        assert_eq!(arabic.as_ref(), "\u{2068}IVM\u{2069}");
        let english = wrap_placeholder(Language::English, "IVM");
        assert_eq!(english.as_ref(), "IVM");
    }
    #[test]
    fn rtl_translations_are_wrapped_for_rendering() {
        let urdu = Localizer::new(Bundle::Cli, Language::Urdu).t("info.started");
        assert!(urdu.starts_with(RIGHT_TO_LEFT_ISOLATE));
        assert!(urdu.ends_with(POP_DIRECTIONAL_ISOLATE));
        let english = Localizer::new(Bundle::Cli, Language::English).t("info.started");
        assert!(!english.starts_with(RIGHT_TO_LEFT_ISOLATE));
        assert!(!english.ends_with(POP_DIRECTIONAL_ISOLATE));
    }
    #[test]
    fn t_with_replaces_placeholders_and_handles_directionality() {
        let english = Localizer::new(Bundle::Cli, Language::English)
            .t_with("info.client_git_sha", &[("sha", "abc123")]);
        assert_eq!(english, "Client git SHA: abc123");
        let urdu = Localizer::new(Bundle::Cli, Language::Urdu)
            .t_with("info.client_git_sha", &[("sha", "abc123")]);
        assert!(urdu.starts_with(RIGHT_TO_LEFT_ISOLATE));
        assert!(urdu.ends_with(POP_DIRECTIONAL_ISOLATE));
        assert!(
            urdu.contains("\u{2068}abc123\u{2069}"),
            "placeholder must be wrapped for RTL languages: {urdu:?}"
        );
    }
    #[test]
    fn localizer_falls_back_to_english_translation() {
        let localizer = Localizer {
            language: Language::Arabic,
            translations: Arc::default(),
            default_translations: Bundle::Cli.translations(Language::English),
        };
        assert_eq!(
            localizer.t("info.started"),
            format!("{RIGHT_TO_LEFT_ISOLATE}CLI started{POP_DIRECTIONAL_ISOLATE}")
        );
        assert_eq!(
            localizer.t("unknown.key"),
            format!("{RIGHT_TO_LEFT_ISOLATE}unknown.key{POP_DIRECTIONAL_ISOLATE}")
        );
    }
    #[test]
    fn rtl_language_detection_matches_catalog() {
        let rtl_languages = [
            Language::Arabic,
            Language::Hebrew,
            Language::Farsi,
            Language::Urdu,
            Language::Divehi,
        ];
        for &language in &rtl_languages {
            assert!(
                is_rtl_language(language),
                "expected {language:?} to be treated as RTL"
            );
        }
        let ltr_languages = [Language::English, Language::Japanese, Language::French];
        for &language in &ltr_languages {
            assert!(
                !is_rtl_language(language),
                "expected {language:?} to be treated as LTR"
            );
        }
    }
    #[test]
    fn cli_translations_are_complete() {
        assert_bundle_translations(Bundle::Cli);
    }
    #[test]
    fn daemon_translations_are_complete() {
        assert_bundle_translations(Bundle::Daemon);
    }
    fn assert_bundle_translations(bundle: Bundle) {
        use std::collections::{BTreeMap, BTreeSet};
        let english = bundle.translations(Language::English);
        let english_keys: BTreeSet<_> = english.keys().cloned().collect();
        let english_placeholders: BTreeMap<_, _> = english
            .iter()
            .map(|(key, value)| (key.clone(), extract_placeholders(value)))
            .collect();
        for &language in Language::ALL {
            let translations = bundle.translations(language);
            let keys: BTreeSet<_> = translations.keys().cloned().collect();
            assert_eq!(
                english_keys,
                keys,
                "bundle {} missing or extra keys for language {:?}",
                bundle.name(),
                language
            );
            for key in &english_keys {
                let placeholders = extract_placeholders(
                    translations
                        .get(key)
                        .unwrap_or_else(|| panic!("key `{key}` missing for {language:?}")),
                );
                let expected = english_placeholders
                    .get(key)
                    .unwrap_or_else(|| panic!("key `{key}` missing from English bundle"));
                assert_eq!(
                    expected,
                    &placeholders,
                    "placeholder mismatch for key `{key}` in bundle {} for language {:?}",
                    bundle.name(),
                    language
                );
            }
        }
    }
    fn extract_placeholders(text: &str) -> std::collections::BTreeSet<String> {
        use std::collections::BTreeSet;
        let mut placeholders = BTreeSet::new();
        let mut remainder = text;
        while let Some(start) = remainder.find('{') {
            let after_start = &remainder[start + 1..];
            if let Some(end) = after_start.find('}') {
                let candidate = &after_start[..end];
                if !candidate.is_empty()
                    && candidate
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
                {
                    placeholders.insert(candidate.to_string());
                }
                remainder = &after_start[end + 1..];
            } else {
                break;
            }
        }
        placeholders
    }
}
