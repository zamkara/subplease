//! User interface localization.
//!
//! Every message shown to users has a [`Msg`] identifier whose text lives in
//! `locales/<code>.txt`. English (`en.txt`) is the source catalog; other
//! catalogs may be partial and fall back to English per message. Catalogs
//! are embedded at build time by `build.rs`, so adding a language needs only
//! a new file.

pub mod catalog;
mod messages;

pub use catalog::{Catalog, CatalogIssue, render};
pub use messages::Msg;

use crate::lang::{LanguageSetting, LocaleEnv};
use std::fmt;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));
}

/// The source language of the interface.
pub const SOURCE_LOCALE: &str = "en";

/// Codes of all embedded UI catalogs, sorted.
pub fn available() -> Vec<&'static str> {
    embedded::CATALOGS.iter().map(|(code, _)| *code).collect()
}

/// Raw catalog source for a code, if embedded.
pub fn source(code: &str) -> Option<&'static str> {
    embedded::CATALOGS
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, text)| *text)
}

/// Match a language tag to an embedded catalog: exact tag first (`pt-BR`),
/// then the base language (`es-MX` -> `es`).
pub fn match_catalog(tag: &str) -> Option<&'static str> {
    let tag = tag.trim().replace('_', "-");
    let codes = available();
    if let Some(c) = codes.iter().find(|c| c.eq_ignore_ascii_case(&tag)) {
        return Some(c);
    }
    let base = tag.split('-').next().unwrap_or("");
    codes.into_iter().find(|c| c.eq_ignore_ascii_case(base))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownUiLanguage(pub String);

/// Resolve the interface language: command line, config, locale, English.
pub fn resolve_ui_language(
    cli: Option<&str>,
    config: &LanguageSetting,
    env: &LocaleEnv,
) -> Result<&'static str, UnknownUiLanguage> {
    let explicit = cli
        .map(LanguageSetting::parse)
        .unwrap_or_else(|| config.clone());
    match explicit {
        LanguageSetting::Code(code) => match_catalog(&code).ok_or(UnknownUiLanguage(code)),
        LanguageSetting::Auto => Ok(env
            .language_tag()
            .and_then(|t| match_catalog(&t))
            .unwrap_or(SOURCE_LOCALE)),
    }
}

/// Looks up messages in the selected catalog with English fallback.
pub struct Localizer {
    code: &'static str,
    selected: Catalog,
    english: Catalog,
}

impl Localizer {
    pub fn new(code: &str) -> Self {
        let code = match_catalog(code).unwrap_or(SOURCE_LOCALE);
        let load = |c: &str| source(c).map(|s| Catalog::parse(s).0).unwrap_or_default();
        Self {
            code,
            selected: load(code),
            english: load(SOURCE_LOCALE),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    fn template(&self, msg: Msg) -> &str {
        self.selected
            .get(msg.key())
            .or_else(|| self.english.get(msg.key()))
            .unwrap_or(msg.key())
    }

    pub fn text(&self, msg: Msg) -> String {
        render(self.template(msg), &[])
    }

    pub fn fmt(&self, msg: Msg, args: &[(&str, &dyn fmt::Display)]) -> String {
        render(self.template(msg), args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn env(all: Option<&str>, lang: Option<&str>) -> LocaleEnv {
        LocaleEnv {
            lc_all: all.map(Into::into),
            lc_messages: None,
            lang: lang.map(Into::into),
        }
    }

    #[test]
    fn every_catalog_parses_cleanly() {
        for code in available() {
            let (_, issues) = Catalog::parse(source(code).unwrap_or(""));
            assert!(issues.is_empty(), "{code}.txt: {issues:?}");
        }
    }

    #[test]
    fn english_defines_exactly_the_message_ids() {
        let (en, _) = Catalog::parse(source("en").unwrap());
        let defined: BTreeSet<&str> = en.keys().collect();
        let used: BTreeSet<&str> = Msg::ALL.iter().map(|m| m.key()).collect();
        let missing: Vec<_> = used.difference(&defined).collect();
        let unused: Vec<_> = defined.difference(&used).collect();
        assert!(missing.is_empty(), "missing in en.txt: {missing:?}");
        assert!(unused.is_empty(), "unused in en.txt: {unused:?}");
    }

    #[test]
    fn translations_use_known_keys_and_same_placeholders() {
        let (en, _) = Catalog::parse(source("en").unwrap());
        for code in available() {
            let (c, _) = Catalog::parse(source(code).unwrap());
            for key in c.keys() {
                let english = en.get(key);
                assert!(english.is_some(), "{code}.txt: unknown key {key}");
                assert_eq!(
                    catalog::placeholders(c.get(key).unwrap_or("")),
                    catalog::placeholders(english.unwrap_or("")),
                    "{code}.txt: placeholders differ for {key}"
                );
            }
        }
    }

    #[test]
    fn spanish_is_complete() {
        let (es, _) = Catalog::parse(source("es").unwrap());
        let missing: Vec<_> = Msg::ALL
            .iter()
            .filter(|m| es.get(m.key()).is_none())
            .collect();
        assert!(missing.is_empty(), "es.txt missing: {missing:?}");
    }

    #[test]
    fn ui_language_precedence() {
        let auto = LanguageSetting::Auto;
        let es = LanguageSetting::Code("es".into());
        assert_eq!(
            resolve_ui_language(None, &auto, &env(None, Some("es_ES.UTF-8"))),
            Ok("es")
        );
        assert_eq!(
            resolve_ui_language(None, &auto, &env(None, Some("en_US.UTF-8"))),
            Ok("en")
        );
        assert_eq!(
            resolve_ui_language(None, &auto, &env(Some("es_MX.UTF-8"), Some("en_US.UTF-8"))),
            Ok("es")
        );
        assert_eq!(
            resolve_ui_language(None, &auto, &env(None, Some("id_ID.UTF-8"))),
            Ok("en"),
            "unsupported locale falls back"
        );
        assert_eq!(
            resolve_ui_language(None, &es, &env(None, Some("en_US.UTF-8"))),
            Ok("es"),
            "config beats locale"
        );
        assert_eq!(
            resolve_ui_language(Some("en"), &es, &env(None, None)),
            Ok("en"),
            "CLI beats config"
        );
        assert_eq!(
            resolve_ui_language(Some("auto"), &es, &env(None, Some("es_ES"))),
            Ok("es")
        );
        assert_eq!(
            resolve_ui_language(Some("xx"), &auto, &env(None, None)),
            Err(UnknownUiLanguage("xx".into()))
        );
    }

    #[test]
    fn missing_message_falls_back_to_english() {
        let mut l = Localizer::new("es");
        assert_eq!(l.code(), "es");
        l.selected = Catalog::parse("").0;
        assert_eq!(
            l.text(Msg::RunNoVideos),
            Localizer::new("en").text(Msg::RunNoVideos)
        );
        assert_eq!(Localizer::new("zz").code(), "en");
    }

    #[test]
    fn spanish_differs_from_english() {
        assert_ne!(
            Localizer::new("es").text(Msg::Help),
            Localizer::new("en").text(Msg::Help)
        );
    }
}
