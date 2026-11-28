//! Persistent configuration and API key storage.
//!
//! The file lives at `$XDG_CONFIG_HOME/subplease/config.toml` (default
//! `~/.config/subplease/config.toml`), is created with mode 0600 inside a
//! 0700 directory, and is always rewritten atomically. It uses a small TOML
//! subset: `key = "value"` lines and `#` comments.

use crate::fsio;
use crate::lang::LanguageSetting;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "config.toml";
/// Key file written by earlier versions.
pub const LEGACY_KEY_FILE: &str = "api-key";
/// Environment variable that supplies a key for one run without saving it.
pub const KEY_ENV: &str = "SUBPLEASE_API_KEY";

/// An API key. Never printed: `Debug` and `Display` are redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    Empty,
    TooLong,
    InvalidCharacters,
}

/// Validate an API key as entered by a user.
pub fn parse_key(input: &str) -> Result<Secret, KeyError> {
    let key = input.trim();
    if key.is_empty() {
        Err(KeyError::Empty)
    } else if key.len() > 512 {
        Err(KeyError::TooLong)
    } else if !key
        .bytes()
        .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
    {
        Err(KeyError::InvalidCharacters)
    } else {
        Ok(Secret(key.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub api_key: Option<Secret>,
    pub language: LanguageSetting,
    pub ui_language: LanguageSetting,
    /// Check for a new release at most once a day during normal runs.
    pub check_updates: bool,
    /// Unrecognised lines, preserved verbatim when the file is rewritten.
    unknown: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_key: None,
            language: LanguageSetting::Auto,
            ui_language: LanguageSetting::Auto,
            check_updates: true,
            unknown: Vec::new(),
        }
    }
}

/// Things worth telling the user after loading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigEvent {
    Created,
    MigratedLegacyKey(PathBuf),
    PermissionsTightened,
    UnknownSetting { line: usize, key: String },
    MalformedLine { line: usize },
    InvalidStoredKey,
}

#[derive(Debug)]
pub enum ConfigError {
    NoHome,
    Read(PathBuf, io::Error),
    Write(PathBuf, io::Error),
}

fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parse a TOML basic string or a bare word.
fn unquote(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let Some(inner) = raw.strip_prefix('"') else {
        // Bare values are tolerated for hand-edited files (`language = id`).
        let bare = raw.split('#').next().unwrap_or("").trim();
        return (!bare.is_empty() && !bare.contains(char::is_whitespace)).then(|| bare.to_owned());
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let rest: String = chars.collect();
                let rest = rest.trim();
                return (rest.is_empty() || rest.starts_with('#')).then_some(out);
            }
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

impl Config {
    pub fn parse(text: &str) -> (Self, Vec<ConfigEvent>) {
        let mut config = Self::default();
        let mut events = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let parsed = trimmed
                .split_once('=')
                .and_then(|(k, v)| Some((k.trim(), unquote(v)?)));
            let Some((key, value)) = parsed else {
                events.push(ConfigEvent::MalformedLine { line: i + 1 });
                config.unknown.push(line.to_owned());
                continue;
            };
            match key {
                "api_key" if value.trim().is_empty() => {}
                "api_key" => match parse_key(&value) {
                    Ok(k) => config.api_key = Some(k),
                    Err(_) => events.push(ConfigEvent::InvalidStoredKey),
                },
                "language" => config.language = LanguageSetting::parse(&value),
                "ui_language" => config.ui_language = LanguageSetting::parse(&value),
                "check_updates" => match value.trim() {
                    "true" => config.check_updates = true,
                    "false" => config.check_updates = false,
                    _ => {
                        events.push(ConfigEvent::MalformedLine { line: i + 1 });
                        config.unknown.push(line.to_owned());
                    }
                },
                other => {
                    events.push(ConfigEvent::UnknownSetting {
                        line: i + 1,
                        key: other.to_owned(),
                    });
                    config.unknown.push(line.to_owned());
                }
            }
        }
        (config, events)
    }

    pub fn render(&self) -> String {
        let mut out = String::from(
            "# subplease configuration. Edit freely or use `subplease config`.\n\
             # language and ui_language accept a code such as \"id\" or \"auto\".\n\
             # check_updates = false turns off the daily check for a new version.\n",
        );
        out.push_str(&format!(
            "api_key = {}\n",
            quote(self.api_key.as_ref().map_or("", Secret::expose))
        ));
        out.push_str(&format!(
            "language = {}\n",
            quote(self.language.as_config_value())
        ));
        out.push_str(&format!(
            "ui_language = {}\n",
            quote(self.ui_language.as_config_value())
        ));
        out.push_str(&format!("check_updates = {}\n", self.check_updates));
        for line in &self.unknown {
            out.push_str(line);
            out.push('\n');
        }
        out
    }
}

/// Location of the config directory from environment values.
pub fn config_dir(xdg_config_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    match xdg_config_home.filter(|v| Path::new(v).is_absolute()) {
        Some(x) => Some(PathBuf::from(x).join("subplease")),
        None => home
            .filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join(".config").join("subplease")),
    }
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn from_env() -> Result<Self, ConfigError> {
        let xdg = std::env::var("XDG_CONFIG_HOME").ok();
        let home = std::env::var("HOME").ok();
        config_dir(xdg.as_deref(), home.as_deref())
            .map(|dir| Self { dir })
            .ok_or(ConfigError::NoHome)
    }

    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    fn ensure_dir(&self) -> Result<(), ConfigError> {
        let err = |e| ConfigError::Write(self.dir.clone(), e);
        if !self.dir.exists() {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&self.dir).map_err(err)?;
        }
        Ok(())
    }

    /// Load the config, creating it (and migrating a legacy key) if needed.
    pub fn load_or_create(&self) -> Result<(Config, Vec<ConfigEvent>), ConfigError> {
        let path = self.path();
        let (mut config, mut events, exists) = match fs::read_to_string(&path) {
            Ok(text) => {
                let (c, e) = Config::parse(&text);
                (c, e, true)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (Config::default(), Vec::new(), false),
            Err(e) => return Err(ConfigError::Read(path, e)),
        };
        let mut dirty = !exists;
        if config.api_key.is_none() {
            let legacy = self.dir.join(LEGACY_KEY_FILE);
            if let Ok(text) = fs::read_to_string(&legacy)
                && let Ok(key) = parse_key(&text)
            {
                config.api_key = Some(key);
                events.push(ConfigEvent::MigratedLegacyKey(legacy));
                dirty = true;
            }
        }
        if dirty {
            self.save(&config)?;
            if !exists {
                events.insert(0, ConfigEvent::Created);
            }
        } else if self.tighten_permissions()? {
            events.push(ConfigEvent::PermissionsTightened);
        }
        Ok((config, events))
    }

    #[cfg(unix)]
    fn tighten_permissions(&self) -> Result<bool, ConfigError> {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path();
        let meta = fs::metadata(&path).map_err(|e| ConfigError::Read(path.clone(), e))?;
        if meta.permissions().mode() & 0o077 == 0 {
            return Ok(false);
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|e| ConfigError::Write(path, e))?;
        Ok(true)
    }

    #[cfg(not(unix))]
    fn tighten_permissions(&self) -> Result<bool, ConfigError> {
        Ok(false)
    }

    pub fn save(&self, config: &Config) -> Result<(), ConfigError> {
        self.ensure_dir()?;
        let path = self.path();
        fsio::write_atomic(&path, config.render().as_bytes(), 0o600)
            .map_err(|e| ConfigError::Write(path.clone(), e))?;
        self.tighten_permissions().map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(tag: &str) -> Store {
        let dir = std::env::temp_dir()
            .join(format!("subplease-config-{tag}-{}", std::process::id()))
            .join("sub plëase");
        let _ = fs::remove_dir_all(dir.parent().unwrap_or(&dir));
        Store::at(dir)
    }

    #[test]
    fn round_trip_and_unknown_lines() {
        let (c, events) = Config::parse(
            "# c\napi_key = \"ab\\\"c\"\nlanguage = id\nui_language = \"es\" # note\ncolor = \"x\"\nbroken line\n",
        );
        assert_eq!(c.api_key, None, "quotes are not valid key characters");
        assert!(events.contains(&ConfigEvent::InvalidStoredKey));
        assert_eq!(c.language, LanguageSetting::Code("id".into()));
        assert_eq!(c.ui_language, LanguageSetting::Code("es".into()));
        assert!(events.contains(&ConfigEvent::UnknownSetting {
            line: 5,
            key: "color".into()
        }));
        assert!(events.contains(&ConfigEvent::MalformedLine { line: 6 }));
        let text = c.render();
        assert!(text.contains("color = \"x\"\nbroken line\n"));
        let (again, _) = Config::parse(&text);
        assert_eq!(again, c);
    }

    #[test]
    fn secret_is_redacted() {
        let k = parse_key("  sk-123  ").unwrap();
        assert_eq!(k.expose(), "sk-123");
        assert_eq!(format!("{k:?}"), "Secret(<redacted>)");
        assert_eq!(parse_key(" \n"), Err(KeyError::Empty));
        assert_eq!(parse_key("a b"), Err(KeyError::InvalidCharacters));
    }

    #[test]
    fn dir_resolution() {
        // Absolute paths differ per platform (`/x` is relative on Windows).
        let base = std::env::temp_dir();
        let base_str = base.to_str().unwrap();
        assert_eq!(
            config_dir(Some(base_str), Some("h")),
            Some(base.join("subplease"))
        );
        assert_eq!(
            config_dir(Some("relative"), Some(base_str)),
            Some(base.join(".config").join("subplease"))
        );
        assert_eq!(config_dir(None, Some("")), None);
    }

    #[test]
    fn creates_private_config_and_migrates_legacy_key() {
        let s = store("create");
        fs::create_dir_all(s.path().parent().unwrap()).unwrap();
        fs::write(s.path().with_file_name(LEGACY_KEY_FILE), "legacy-key-123\n").unwrap();
        let (c, events) = s.load_or_create().unwrap();
        assert_eq!(
            c.api_key.as_ref().map(Secret::expose),
            Some("legacy-key-123")
        );
        assert_eq!(events.first(), Some(&ConfigEvent::Created));
        assert!(matches!(
            events.get(1),
            Some(ConfigEvent::MigratedLegacyKey(_))
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(s.path()).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        // Second load: nothing to report, nothing rewritten.
        let (_, events) = s.load_or_create().unwrap();
        assert!(events.is_empty(), "{events:?}");
        // Replace the key.
        let mut c = c;
        c.api_key = Some(parse_key("new-key").unwrap());
        s.save(&c).unwrap();
        let (c2, _) = s.load_or_create().unwrap();
        assert_eq!(c2.api_key.as_ref().map(Secret::expose), Some("new-key"));
        let _ = fs::remove_dir_all(s.path().parent().unwrap().parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn loose_permissions_are_tightened() {
        use std::os::unix::fs::PermissionsExt;
        let s = store("perm");
        s.save(&Config::default()).unwrap();
        fs::set_permissions(s.path(), fs::Permissions::from_mode(0o644)).unwrap();
        let (_, events) = s.load_or_create().unwrap();
        assert!(events.contains(&ConfigEvent::PermissionsTightened));
        assert_eq!(
            fs::metadata(s.path()).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(s.path().parent().unwrap().parent().unwrap());
    }

    #[test]
    fn partial_write_leaves_previous_config_intact() {
        let s = store("partial");
        let mut c = Config {
            api_key: Some(parse_key("first").unwrap()),
            ..Config::default()
        };
        s.save(&c).unwrap();
        // Simulate an interrupted write: a stale temp file remains.
        fs::write(fsio::temp_path(&s.path()), "api_key = \"tru").unwrap();
        let (loaded, _) = s.load_or_create().unwrap();
        assert_eq!(loaded.api_key.as_ref().map(Secret::expose), Some("first"));
        c.api_key = Some(parse_key("second").unwrap());
        s.save(&c).unwrap();
        assert!(!fsio::temp_path(&s.path()).exists());
        let _ = fs::remove_dir_all(s.path().parent().unwrap().parent().unwrap());
    }
}
