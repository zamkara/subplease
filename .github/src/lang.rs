//! Subtitle languages and system-locale detection.
//!
//! A [`Language`] couples the filename suffix written beside a video
//! (`<video>.<suffix>.srt`), the name SubSource uses in its `language`
//! query parameter, and a few accepted spellings for user input.

use std::fmt;

/// A subtitle language supported by subplease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language {
    /// Filename suffix, an IETF/ISO 639-1 tag recognised by common players.
    pub suffix: &'static str,
    /// Value SubSource expects in its `language` parameter.
    pub api_name: &'static str,
    /// English display name.
    pub english_name: &'static str,
    /// Extra accepted spellings (ISO 639-2 codes, names).
    aliases: &'static [&'static str],
    /// Whether legacy 8-bit subtitle files in this language are most likely
    /// Windows-1252, which lets the decoder accept them.
    pub latin_script: bool,
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.suffix)
    }
}

macro_rules! lang {
    ($suffix:literal, $api:literal, $name:literal, $latin:literal, [$($alias:literal),*]) => {
        Language { suffix: $suffix, api_name: $api, english_name: $name, latin_script: $latin, aliases: &[$($alias),*] }
    };
}

/// All supported subtitle languages. API names follow the language slugs
/// used by subsource.net (lowercase English names, underscores for spaces).
pub const LANGUAGES: &[Language] = &[
    lang!("ar", "arabic", "Arabic", false, ["ara"]),
    lang!("bg", "bulgarian", "Bulgarian", false, ["bul"]),
    lang!("bn", "bengali", "Bengali", false, ["ben"]),
    lang!("cs", "czech", "Czech", false, ["ces", "cze"]),
    lang!("da", "danish", "Danish", true, ["dan"]),
    lang!("de", "german", "German", true, ["deu", "ger"]),
    lang!("el", "greek", "Greek", false, ["ell", "gre"]),
    ENGLISH,
    lang!("es", "spanish", "Spanish", true, ["spa"]),
    lang!(
        "fa",
        "farsi_persian",
        "Farsi/Persian",
        false,
        ["fas", "per", "farsi", "persian"]
    ),
    lang!("fi", "finnish", "Finnish", true, ["fin"]),
    lang!("fr", "french", "French", true, ["fra", "fre"]),
    lang!("he", "hebrew", "Hebrew", false, ["heb"]),
    lang!("hi", "hindi", "Hindi", false, ["hin"]),
    lang!("hr", "croatian", "Croatian", false, ["hrv"]),
    lang!("hu", "hungarian", "Hungarian", false, ["hun"]),
    lang!("id", "indonesian", "Indonesian", true, ["ind"]),
    lang!("it", "italian", "Italian", true, ["ita"]),
    lang!("ja", "japanese", "Japanese", false, ["jpn"]),
    lang!("ko", "korean", "Korean", false, ["kor"]),
    lang!("ms", "malay", "Malay", true, ["msa", "may"]),
    lang!("nl", "dutch", "Dutch", true, ["nld", "dut"]),
    lang!("no", "norwegian", "Norwegian", true, ["nor", "nb"]),
    lang!("pl", "polish", "Polish", false, ["pol"]),
    lang!("pt", "portuguese", "Portuguese", true, ["por"]),
    lang!(
        "pt-BR",
        "brazilian_portuguese",
        "Brazilian Portuguese",
        true,
        ["brazilian", "pob"]
    ),
    lang!("ro", "romanian", "Romanian", false, ["ron", "rum"]),
    lang!("ru", "russian", "Russian", false, ["rus"]),
    lang!("sr", "serbian", "Serbian", false, ["srp"]),
    lang!("sv", "swedish", "Swedish", true, ["swe"]),
    lang!("th", "thai", "Thai", false, ["tha"]),
    lang!("tr", "turkish", "Turkish", false, ["tur"]),
    lang!("uk", "ukrainian", "Ukrainian", false, ["ukr"]),
    lang!("vi", "vietnamese", "Vietnamese", false, ["vie"]),
];

/// The fallback language.
pub const ENGLISH: Language = lang!("en", "english", "English", true, ["eng"]);

pub fn english() -> Language {
    ENGLISH
}

fn normalize(input: &str) -> String {
    input.trim().to_ascii_lowercase().replace('_', "-")
}

/// Resolve user input such as `id`, `ind`, `Indonesian`, `pt_BR` or
/// `es-MX`. Returns `None` when the input names no supported language.
pub fn parse_language(input: &str) -> Option<Language> {
    let wanted = normalize(input);
    if wanted.is_empty() {
        return None;
    }
    let exact = LANGUAGES.iter().copied().find(|l| {
        l.suffix.eq_ignore_ascii_case(&wanted)
            || normalize(l.api_name) == wanted
            || l.english_name.eq_ignore_ascii_case(&wanted)
            || l.aliases.iter().any(|a| a.eq_ignore_ascii_case(&wanted))
    });
    if exact.is_some() {
        return exact;
    }
    // A region tag that has no dedicated entry falls back to the base
    // language (`es-MX` -> `es`), but only for well-formed tags.
    let (base, region) = wanted.split_once('-')?;
    let region_ok =
        (2..=3).contains(&region.len()) && region.chars().all(|c| c.is_ascii_alphanumeric());
    if !region_ok {
        return None;
    }
    LANGUAGES
        .iter()
        .copied()
        .find(|l| l.suffix == base || l.aliases.contains(&base))
}

/// A language selection as stored in config or given on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanguageSetting {
    /// Follow the system locale.
    Auto,
    /// A specific language code, validated by the consumer.
    Code(String),
}

impl LanguageSetting {
    pub fn parse(input: &str) -> Self {
        if input.trim().eq_ignore_ascii_case("auto") || input.trim().is_empty() {
            Self::Auto
        } else {
            Self::Code(input.trim().to_owned())
        }
    }

    pub fn as_config_value(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::Code(code) => code,
        }
    }
}

/// Locale environment variables, read once so pure code can be tested.
#[derive(Debug, Clone, Default)]
pub struct LocaleEnv {
    pub lc_all: Option<String>,
    pub lc_messages: Option<String>,
    pub lang: Option<String>,
}

impl LocaleEnv {
    pub fn from_process() -> Self {
        let get = |name| std::env::var(name).ok();
        Self {
            lc_all: get("LC_ALL"),
            lc_messages: get("LC_MESSAGES"),
            lang: get("LANG"),
        }
    }

    /// The effective message locale, following POSIX precedence:
    /// `LC_ALL`, then `LC_MESSAGES`, then `LANG`. Empty values are skipped.
    pub fn effective(&self) -> Option<&str> {
        [&self.lc_all, &self.lc_messages, &self.lang]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .find(|v| !v.trim().is_empty())
    }

    /// The language tag of the effective locale, e.g. `id-ID` for
    /// `id_ID.UTF-8`. `C` and `POSIX` yield `None`.
    pub fn language_tag(&self) -> Option<String> {
        let raw = self.effective()?;
        let base = raw.split(['.', '@']).next().unwrap_or("");
        if base.is_empty() || base == "C" || base == "POSIX" {
            return None;
        }
        Some(base.replace('_', "-"))
    }
}

/// How a subtitle language was selected, for reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageSource {
    CommandLine,
    Config,
    Locale,
    Fallback,
}

/// Errors raised when an explicit language is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownLanguage(pub String);

/// Resolve the subtitle language: command line, then config, then system
/// locale, then English. Explicit values that are invalid are errors; an
/// unsupported system locale silently uses English, as documented.
pub fn resolve_subtitle_language(
    cli: Option<&str>,
    config: &LanguageSetting,
    env: &LocaleEnv,
) -> Result<(Language, LanguageSource), UnknownLanguage> {
    if let Some(value) = cli {
        return match LanguageSetting::parse(value) {
            LanguageSetting::Code(code) => parse_language(&code)
                .map(|l| (l, LanguageSource::CommandLine))
                .ok_or(UnknownLanguage(code)),
            LanguageSetting::Auto => Ok(from_locale(env)),
        };
    }
    if let LanguageSetting::Code(code) = config {
        return parse_language(code)
            .map(|l| (l, LanguageSource::Config))
            .ok_or_else(|| UnknownLanguage(code.clone()));
    }
    Ok(from_locale(env))
}

fn from_locale(env: &LocaleEnv) -> (Language, LanguageSource) {
    env.language_tag()
        .and_then(|tag| parse_language(&tag))
        .map(|l| (l, LanguageSource::Locale))
        .unwrap_or((english(), LanguageSource::Fallback))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(all: Option<&str>, messages: Option<&str>, lang: Option<&str>) -> LocaleEnv {
        LocaleEnv {
            lc_all: all.map(str::to_owned),
            lc_messages: messages.map(str::to_owned),
            lang: lang.map(str::to_owned),
        }
    }

    #[test]
    fn parses_codes_names_and_regions() {
        assert_eq!(parse_language("id").map(|l| l.api_name), Some("indonesian"));
        assert_eq!(parse_language("IND").map(|l| l.suffix), Some("id"));
        assert_eq!(parse_language("Indonesian").map(|l| l.suffix), Some("id"));
        assert_eq!(parse_language("id_ID").map(|l| l.suffix), Some("id"));
        assert_eq!(parse_language("pt_BR").map(|l| l.suffix), Some("pt-BR"));
        assert_eq!(parse_language("pt-PT").map(|l| l.suffix), Some("pt"));
        assert_eq!(parse_language("es-MX").map(|l| l.suffix), Some("es"));
        assert_eq!(
            parse_language("farsi").map(|l| l.api_name),
            Some("farsi_persian")
        );
    }

    #[test]
    fn rejects_unknown_codes() {
        for bad in [
            "",
            "xx",
            "english-but-not",
            "id-Indonesia",
            "zz_ZZ",
            "auto-ish",
        ] {
            assert_eq!(parse_language(bad), None, "{bad}");
        }
    }

    #[test]
    fn table_is_consistent() {
        for (i, a) in LANGUAGES.iter().enumerate() {
            for b in &LANGUAGES[i + 1..] {
                assert_ne!(a.suffix, b.suffix);
                assert_ne!(a.api_name, b.api_name);
            }
            assert_eq!(parse_language(a.suffix), Some(*a));
            assert_eq!(parse_language(a.api_name), Some(*a));
            assert!(
                a.api_name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '_')
            );
        }
    }

    #[test]
    fn locale_precedence() {
        let e = env(
            Some("es_ES.UTF-8"),
            Some("id_ID.UTF-8"),
            Some("en_US.UTF-8"),
        );
        assert_eq!(e.language_tag().as_deref(), Some("es-ES"));
        let e = env(Some(""), Some("id_ID.UTF-8"), Some("en_US.UTF-8"));
        assert_eq!(e.language_tag().as_deref(), Some("id-ID"));
        let e = env(None, None, Some("en_US.UTF-8"));
        assert_eq!(e.language_tag().as_deref(), Some("en-US"));
        assert_eq!(env(None, None, Some("C.UTF-8")).language_tag(), None);
        assert_eq!(env(None, None, None).language_tag(), None);
    }

    #[test]
    fn subtitle_language_resolution() {
        let id_env = env(None, None, Some("id_ID.UTF-8"));
        let auto = LanguageSetting::Auto;
        let es = LanguageSetting::Code("es".into());
        let r = resolve_subtitle_language(None, &auto, &id_env).unwrap();
        assert_eq!((r.0.suffix, r.1), ("id", LanguageSource::Locale));
        let r = resolve_subtitle_language(None, &es, &id_env).unwrap();
        assert_eq!((r.0.suffix, r.1), ("es", LanguageSource::Config));
        let r = resolve_subtitle_language(Some("fr"), &es, &id_env).unwrap();
        assert_eq!((r.0.suffix, r.1), ("fr", LanguageSource::CommandLine));
        let r = resolve_subtitle_language(Some("auto"), &es, &id_env).unwrap();
        assert_eq!((r.0.suffix, r.1), ("id", LanguageSource::Locale));
        let unsupported = env(None, None, Some("xh_ZA.UTF-8"));
        let r = resolve_subtitle_language(None, &auto, &unsupported).unwrap();
        assert_eq!((r.0.suffix, r.1), ("en", LanguageSource::Fallback));
        assert_eq!(
            resolve_subtitle_language(Some("klingon"), &auto, &id_env),
            Err(UnknownLanguage("klingon".into()))
        );
        let bad = LanguageSetting::Code("qq".into());
        assert!(resolve_subtitle_language(None, &bad, &id_env).is_err());
    }
}
