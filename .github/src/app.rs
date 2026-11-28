//! Command dispatch and exit codes.

use crate::api::transport::{TransportError, UreqTransport};
use crate::api::{self, Client};
use crate::cli::{self, Cli, Command, ConfigCommand, RunOptions, UsageError};
use crate::config::{self, Config, ConfigError, ConfigEvent, KeyError, Secret, Store};
use crate::i18n::{self, Localizer, Msg};
use crate::lang::{self, LanguageSetting, LanguageSource, LocaleEnv};
use crate::media::scan::{self, ScanError};
use crate::pipeline::{self, RunEnd, Settings, Ui};
use crate::report;
use crate::update::{self, Source, UpdateError};
use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::process::ExitCode;

/// Process exit statuses (documented in `--help` and the README).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Success = 0,
    Failure = 1,
    Usage = 2,
    Key = 3,
    Unresolved = 4,
    Service = 5,
}

impl From<Exit> for ExitCode {
    fn from(e: Exit) -> Self {
        ExitCode::from(e as u8)
    }
}

fn eprint(l: &Localizer, message: &str) {
    let mut err = io::stderr().lock();
    let _ = writeln!(err, "{}", l.fmt(Msg::ErrorPrefix, &[("error", &message)]));
}

fn print(text: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{text}");
}

fn usage_message(l: &Localizer, e: &UsageError) -> String {
    match e {
        UsageError::UnknownOption(o) => l.fmt(Msg::ErrorUnknownOption, &[("option", o)]),
        UsageError::MissingValue(o) => l.fmt(Msg::ErrorMissingValue, &[("option", o)]),
        UsageError::MissingPath => l.text(Msg::ErrorMissingPath),
        UsageError::UnexpectedArgument(a) => {
            l.fmt(Msg::ErrorUnexpectedArgument, &[("argument", a)])
        }
        UsageError::InvalidUtf8 => l.text(Msg::ErrorInvalidUtf8),
        UsageError::MissingConfigCommand => l.text(Msg::ErrorMissingConfigCommand),
        UsageError::UnknownConfigCommand(c) => {
            l.fmt(Msg::ErrorUnknownConfigCommand, &[("command", c)])
        }
        UsageError::MissingLanguage => l.text(Msg::ErrorMissingLanguage),
        UsageError::ExpectedOnOff => l.text(Msg::ErrorExpectedOnOff),
    }
}

fn config_error(l: &Localizer, e: &ConfigError) -> String {
    match e {
        ConfigError::NoHome => l.text(Msg::ErrorConfigNoHome),
        ConfigError::Read(p, err) => l.fmt(
            Msg::ErrorConfigRead,
            &[("path", &p.display()), ("error", err)],
        ),
        ConfigError::Write(p, err) => l.fmt(
            Msg::ErrorConfigWrite,
            &[("path", &p.display()), ("error", err)],
        ),
    }
}

fn report_events(l: &Localizer, store: &Store, events: &[ConfigEvent]) {
    let path = store.path();
    let p = path.display();
    let mut err = io::stderr().lock();
    for e in events {
        let line = match e {
            ConfigEvent::Created => l.fmt(Msg::ConfigCreated, &[("path", &p)]),
            ConfigEvent::MigratedLegacyKey(legacy) => l.fmt(
                Msg::ConfigMigrated,
                &[("legacy", &legacy.display()), ("path", &p)],
            ),
            ConfigEvent::PermissionsTightened => {
                l.fmt(Msg::ConfigPermissionsFixed, &[("path", &p)])
            }
            ConfigEvent::UnknownSetting { line, key } => l.fmt(
                Msg::ConfigUnknownSetting,
                &[("path", &p), ("line", line), ("key", key)],
            ),
            ConfigEvent::MalformedLine { line } => {
                l.fmt(Msg::ConfigMalformedLine, &[("path", &p), ("line", line)])
            }
            ConfigEvent::InvalidStoredKey => l.fmt(Msg::ConfigInvalidStoredKey, &[("path", &p)]),
        };
        let _ = writeln!(err, "{line}");
    }
}

fn read_config_quietly() -> Option<Config> {
    let store = Store::from_env().ok()?;
    let text = std::fs::read_to_string(store.path()).ok()?;
    Some(Config::parse(&text).0)
}

/// Entry point used by `main`.
pub fn run(args: Vec<OsString>) -> ExitCode {
    let env = LocaleEnv::from_process();
    let env_localizer = || {
        Localizer::new(
            i18n::resolve_ui_language(None, &LanguageSetting::Auto, &env)
                .unwrap_or(i18n::SOURCE_LOCALE),
        )
    };
    let cli = match cli::parse(&args) {
        Ok(c) => c,
        Err(e) => {
            let ui_hint = args
                .iter()
                .zip(args.iter().skip(1))
                .find(|(k, _)| *k == "--ui-lang")
                .and_then(|(_, v)| v.to_str());
            let configured = read_config_quietly()
                .map(|c| c.ui_language)
                .unwrap_or(LanguageSetting::Auto);
            let l = i18n::resolve_ui_language(ui_hint, &configured, &env)
                .map(Localizer::new)
                .unwrap_or_else(|_| env_localizer());
            eprint(&l, &usage_message(&l, &e));
            let mut err = io::stderr().lock();
            let _ = writeln!(err, "{}", l.text(Msg::ErrorHint));
            return Exit::Usage.into();
        }
    };
    // Help, version and the language list must work without creating
    // config or touching the network.
    let read_only = matches!(
        cli.command,
        Command::Help | Command::Version | Command::Languages | Command::Update { .. }
    );
    let loaded = if read_only {
        Ok((read_config_quietly().unwrap_or_default(), Vec::new(), None))
    } else {
        Store::from_env().and_then(|s| s.load_or_create().map(|(c, e)| (c, e, Some(s))))
    };
    let configured_ui = loaded
        .as_ref()
        .map(|(c, _, _)| c.ui_language.clone())
        .unwrap_or(LanguageSetting::Auto);
    let l = match i18n::resolve_ui_language(cli.ui_lang.as_deref(), &configured_ui, &env) {
        Ok(code) => Localizer::new(code),
        Err(i18n::UnknownUiLanguage(value)) => {
            let l = env_localizer();
            let available = i18n::available().join(", ");
            let message = l.fmt(
                Msg::ErrorInvalidUiLanguage,
                &[("value", &value), ("available", &available)],
            );
            if cli.ui_lang.is_some() {
                eprint(&l, &message);
                return Exit::Usage.into();
            }
            // A bad stored value must not block `config set-ui-lang`.
            eprint(&l, &message);
            l
        }
    };
    let (config, events, store) = match loaded {
        Ok(x) => x,
        Err(e) => {
            eprint(&l, &config_error(&l, &e));
            return Exit::Failure.into();
        }
    };
    if let Some(store) = &store {
        report_events(&l, store, &events);
    }
    dispatch(cli, config, store, &env, l).into()
}

fn dispatch(cli: Cli, config: Config, store: Option<Store>, env: &LocaleEnv, l: Localizer) -> Exit {
    match cli.command {
        Command::Help => {
            print(&l.text(Msg::Help));
            Exit::Success
        }
        Command::Version => {
            print(&l.fmt(Msg::Version, &[("version", &env!("CARGO_PKG_VERSION"))]));
            Exit::Success
        }
        Command::Languages => {
            languages(&l);
            Exit::Success
        }
        Command::Config(cmd) => match store {
            Some(store) => config_command(cmd, config, &store, env, &l),
            None => Exit::Failure,
        },
        Command::Update { yes } => update_command(yes, &l),
        Command::Run(options) => run_subtitles(options, &config, store.as_ref(), env, l),
    }
}

fn languages(l: &Localizer) {
    print(&l.text(Msg::LanguagesSubtitleHeader));
    for language in lang::LANGUAGES {
        let name = format!("{} ({})", language.english_name, language.api_name);
        print(&l.fmt(
            Msg::LanguagesRow,
            &[("code", &language.suffix), ("name", &name)],
        ));
    }
    print("");
    print(&l.text(Msg::LanguagesUiHeader));
    for code in i18n::available() {
        let name = lang::parse_language(code).map_or(code, |x| x.english_name);
        print(&l.fmt(Msg::LanguagesRow, &[("code", &code), ("name", &name)]));
    }
}

fn setting_label(l: &Localizer, s: &LanguageSetting) -> String {
    match s {
        LanguageSetting::Auto => l.text(Msg::ConfigAuto),
        LanguageSetting::Code(c) => c.clone(),
    }
}

/// Read a key from the terminal with echo disabled when possible.
fn prompt_hidden(l: &Localizer) -> io::Result<String> {
    let mut err = io::stderr().lock();
    let _ = write!(err, "{} ", l.text(Msg::ConfigKeyPrompt));
    let _ = err.flush();
    drop(err);
    // `stty` is the portable POSIX way to toggle echo without libc bindings.
    let stty = |arg: &str| {
        std::fs::File::open("/dev/tty")
            .ok()
            .and_then(|tty| {
                std::process::Command::new("stty")
                    .arg(arg)
                    .stdin(tty)
                    .status()
                    .ok()
            })
            .is_some_and(|s| s.success())
    };
    let hidden = stty("-echo");
    if !hidden {
        let mut err = io::stderr().lock();
        let _ = writeln!(err, "\n{}", l.text(Msg::ConfigKeyEchoWarning));
    }
    let mut line = String::new();
    let result = io::stdin().lock().read_line(&mut line);
    if hidden {
        stty("echo");
        let mut err = io::stderr().lock();
        let _ = writeln!(err);
    }
    result.map(|_| line)
}

fn config_command(
    cmd: ConfigCommand,
    mut config: Config,
    store: &Store,
    env: &LocaleEnv,
    l: &Localizer,
) -> Exit {
    let path = store.path();
    let save = |config: &Config| -> Result<(), Exit> {
        store.save(config).map_err(|e| {
            eprint(l, &config_error(l, &e));
            Exit::Failure
        })
    };
    match cmd {
        ConfigCommand::Path => print(&path.display().to_string()),
        ConfigCommand::SetUpdateCheck(on) => {
            config.check_updates = on;
            if let Err(code) = save(&config) {
                return code;
            }
            let state = l.text(if on { Msg::ConfigOn } else { Msg::ConfigOff });
            print(&l.fmt(Msg::ConfigUpdateCheck, &[("state", &state)]));
        }
        ConfigCommand::Show => {
            let key_state = if std::env::var_os(config::KEY_ENV).is_some_and(|v| !v.is_empty()) {
                Msg::ConfigKeyFromEnv
            } else if config.api_key.is_some() {
                Msg::ConfigKeySet
            } else {
                Msg::ConfigKeyMissing
            };
            let effective = lang::resolve_subtitle_language(None, &config.language, env)
                .map(|(x, _)| format!("{} ({})", x.english_name, x.suffix))
                .unwrap_or_else(|e| format!("{}?", e.0));
            let effective_ui = i18n::resolve_ui_language(None, &config.ui_language, env)
                .unwrap_or(i18n::SOURCE_LOCALE);
            print(&l.fmt(
                Msg::ConfigShow,
                &[
                    ("path", &path.display()),
                    ("key", &l.text(key_state)),
                    ("language", &setting_label(l, &config.language)),
                    ("effective_language", &effective),
                    ("ui_language", &setting_label(l, &config.ui_language)),
                    ("effective_ui", &effective_ui),
                    (
                        "update_check",
                        &l.text(if config.check_updates {
                            Msg::ConfigOn
                        } else {
                            Msg::ConfigOff
                        }),
                    ),
                ],
            ));
        }
        ConfigCommand::SetKey { stdin } => {
            let input = if stdin || !io::stdin().is_terminal() {
                let mut text = String::new();
                io::stdin()
                    .lock()
                    .take(4096)
                    .read_to_string(&mut text)
                    .map(|_| text.lines().next().unwrap_or("").to_owned())
            } else {
                prompt_hidden(l)
            };
            let input = match input {
                Ok(i) => i,
                Err(e) => {
                    eprint(l, &l.fmt(Msg::ErrorStdinRead, &[("error", &e)]));
                    return Exit::Failure;
                }
            };
            match config::parse_key(&input) {
                Ok(key) => {
                    config.api_key = Some(key);
                    if let Err(code) = save(&config) {
                        return code;
                    }
                    print(&l.fmt(Msg::ConfigKeySaved, &[("path", &path.display())]));
                }
                Err(e) => {
                    let msg = match e {
                        KeyError::Empty => Msg::ErrorKeyEmpty,
                        KeyError::TooLong => Msg::ErrorKeyTooLong,
                        KeyError::InvalidCharacters => Msg::ErrorKeyInvalid,
                    };
                    eprint(l, &l.text(msg));
                    return Exit::Usage;
                }
            }
        }
        ConfigCommand::UnsetKey => {
            config.api_key = None;
            if let Err(code) = save(&config) {
                return code;
            }
            print(&l.fmt(Msg::ConfigKeyRemoved, &[("path", &path.display())]));
        }
        ConfigCommand::SetLang(value) => {
            let setting = LanguageSetting::parse(&value);
            let message = match &setting {
                LanguageSetting::Auto => l.text(Msg::ConfigLanguageAuto),
                LanguageSetting::Code(code) => match lang::parse_language(code) {
                    Some(x) => {
                        config.language = LanguageSetting::Code(x.suffix.to_owned());
                        l.fmt(
                            Msg::ConfigLanguageSaved,
                            &[("language", &format!("{} ({})", x.english_name, x.suffix))],
                        )
                    }
                    None => {
                        eprint(l, &l.fmt(Msg::ErrorInvalidLanguage, &[("value", code)]));
                        return Exit::Usage;
                    }
                },
            };
            if setting == LanguageSetting::Auto {
                config.language = LanguageSetting::Auto;
            }
            if let Err(code) = save(&config) {
                return code;
            }
            print(&message);
        }
        ConfigCommand::SetUiLang(value) => {
            let message = match LanguageSetting::parse(&value) {
                LanguageSetting::Auto => {
                    config.ui_language = LanguageSetting::Auto;
                    l.text(Msg::ConfigUiLanguageAuto)
                }
                LanguageSetting::Code(code) => match i18n::match_catalog(&code) {
                    Some(c) => {
                        config.ui_language = LanguageSetting::Code(c.to_owned());
                        l.fmt(Msg::ConfigUiLanguageSaved, &[("language", &c)])
                    }
                    None => {
                        let available = i18n::available().join(", ");
                        eprint(
                            l,
                            &l.fmt(
                                Msg::ErrorInvalidUiLanguage,
                                &[("value", &code), ("available", &available)],
                            ),
                        );
                        return Exit::Usage;
                    }
                },
            };
            if let Err(code) = save(&config) {
                return code;
            }
            print(&message);
        }
    }
    Exit::Success
}

fn api_key(config: &Config) -> Option<Secret> {
    std::env::var(config::KEY_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .and_then(|v| config::parse_key(&v).ok())
        .or_else(|| config.api_key.clone())
}

fn run_subtitles(
    options: RunOptions,
    config: &Config,
    store: Option<&Store>,
    env: &LocaleEnv,
    l: Localizer,
) -> Exit {
    let (language, source) =
        match lang::resolve_subtitle_language(options.lang.as_deref(), &config.language, env) {
            Ok(x) => x,
            Err(lang::UnknownLanguage(value)) => {
                eprint(&l, &l.fmt(Msg::ErrorInvalidLanguage, &[("value", &value)]));
                return Exit::Usage;
            }
        };
    let ui = Ui {
        l,
        verbose: options.verbose,
    };
    let source_text = ui.l.text(match source {
        LanguageSource::CommandLine => Msg::SourceCli,
        LanguageSource::Config => Msg::SourceConfig,
        LanguageSource::Locale => Msg::SourceLocale,
        LanguageSource::Fallback => Msg::SourceFallback,
    });
    ui.info(&ui.l.fmt(
        Msg::RunLanguage,
        &[
            ("name", &language.english_name),
            ("code", &language.suffix),
            ("source", &source_text),
        ],
    ));
    if options.dry_run {
        ui.info(&ui.l.text(Msg::RunDryRun));
    }
    let discoveries = match pipeline::discover_all(&options.paths) {
        Ok(d) => d,
        Err(ScanError::Inaccessible(path, e)) => {
            eprint(
                &ui.l,
                &ui.l.fmt(
                    Msg::ErrorPathInaccessible,
                    &[("path", &path.display()), ("error", &e)],
                ),
            );
            return Exit::Usage;
        }
        Err(ScanError::UnsupportedFile(path)) => {
            let extensions = scan::VIDEO_EXTENSIONS.join(", ");
            eprint(
                &ui.l,
                &ui.l.fmt(
                    Msg::ErrorUnsupportedFile,
                    &[("path", &path.display()), ("extensions", &extensions)],
                ),
            );
            return Exit::Usage;
        }
    };
    let settings = Settings {
        language,
        dry_run: options.dry_run,
        offline: options.offline,
        force: options.force,
        accept_unverified: options.accept_unverified,
        verbose: options.verbose,
    };
    let base =
        std::env::var(api::BASE_URL_ENV).unwrap_or_else(|_| api::DEFAULT_BASE_URL.to_owned());
    let mut client = match (options.offline, api_key(config)) {
        (false, Some(key)) => match Client::new(UreqTransport::new(), &base, key) {
            Ok(c) => Some(c),
            Err(e) => {
                eprint(&ui.l, &report::api_error(&ui.l, &e));
                return Exit::Usage;
            }
        },
        _ => None,
    };
    let (counts, end) = pipeline::run(&discoveries, &settings, client.as_mut(), &ui);
    ui.out(&report::summary(&ui.l, &counts, settings.dry_run));
    // Daily, quiet, interactive-only: scripts and pipes never trigger it.
    let check = config.check_updates
        && !settings.offline
        && std::env::var_os(update::NO_CHECK_ENV).is_none()
        && io::stderr().is_terminal();
    if let Some(store) = store.filter(|_| check) {
        let transport = UreqTransport::with_timeout(update::BACKGROUND_TIMEOUT);
        if let Some(release) = update::background_check(&transport, store.dir()) {
            ui.info(
                &ui.l
                    .fmt(Msg::UpdateNotice, &[("latest", &release.version_text())]),
            );
        }
    }
    match end {
        RunEnd::Complete => Exit::Success,
        RunEnd::Unresolved => Exit::Unresolved,
        RunEnd::NoKey => {
            eprint(&ui.l, &ui.l.text(Msg::ErrorNoKey));
            Exit::Key
        }
        RunEnd::KeyRejected => Exit::Key,
        RunEnd::ServiceUnavailable => Exit::Service,
    }
}

fn update_error(
    l: &Localizer,
    e: &UpdateError,
    release: &str,
    exe: &std::path::Path,
) -> (String, Exit) {
    match e {
        UpdateError::Network(t) => {
            let detail = match t {
                TransportError::Timeout => l.text(Msg::ApiTimeout),
                TransportError::TooLarge => l.text(Msg::ApiTooLarge),
                TransportError::Connect(m) | TransportError::Interrupted(m) => m.clone(),
            };
            (
                l.fmt(Msg::UpdateNetwork, &[("error", &detail)]),
                Exit::Service,
            )
        }
        UpdateError::Status(s) => (l.fmt(Msg::UpdateStatus, &[("status", s)]), Exit::Service),
        UpdateError::BadResponse(d) => (
            l.fmt(Msg::UpdateBadResponse, &[("detail", d)]),
            Exit::Service,
        ),
        UpdateError::NoAsset => (
            l.fmt(
                Msg::UpdateNoAsset,
                &[("latest", &release), ("target", &update::TARGET)],
            ),
            Exit::Failure,
        ),
        UpdateError::Unsigned => (
            l.fmt(Msg::UpdateUnsigned, &[("latest", &release)]),
            Exit::Failure,
        ),
        UpdateError::BadSignature => (l.text(Msg::UpdateBadSignature), Exit::Failure),
        UpdateError::BadChecksum => (l.text(Msg::UpdateBadChecksum), Exit::Failure),
        UpdateError::Install(m) => (
            l.fmt(
                Msg::UpdateInstallFailed,
                &[("path", &exe.display()), ("error", m)],
            ),
            Exit::Failure,
        ),
        UpdateError::SelfTest => (l.text(Msg::UpdateSelfTest), Exit::Failure),
    }
}

/// `subplease -U`: install the latest signed release over this executable.
fn update_command(yes: bool, l: &Localizer) -> Exit {
    let exe = std::env::current_exe().and_then(std::fs::canonicalize);
    let exe = match exe {
        Ok(p) => p,
        Err(e) => {
            eprint(
                l,
                &l.fmt(
                    Msg::UpdateInstallFailed,
                    &[("path", &"subplease"), ("error", &e)],
                ),
            );
            return Exit::Failure;
        }
    };
    let fail = |e: &UpdateError, release: &str| {
        let (message, code) = update_error(l, e, release, &exe);
        eprint(l, &message);
        code
    };
    let source = match Source::from_env() {
        Ok(s) => s,
        Err(e) => return fail(&e, ""),
    };
    info(&l.text(Msg::UpdateChecking));
    let transport = UreqTransport::new();
    let release = match source.latest(&transport) {
        Ok(r) => r,
        Err(e) => return fail(&e, ""),
    };
    let latest = release.version_text().to_owned();
    let current = update::Version::parse(update::VERSION);
    if current.is_some_and(|c| release.version <= c) {
        print(&l.fmt(Msg::UpdateUpToDate, &[("version", &update::VERSION)]));
        return Exit::Success;
    }
    print(&l.fmt(
        Msg::UpdateAvailable,
        &[("latest", &latest), ("current", &update::VERSION)],
    ));
    let cargo_home = std::env::var_os("CARGO_HOME").map(std::path::PathBuf::from);
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    if update::installed_by_cargo(&exe, cargo_home.as_deref(), home.as_deref()) {
        print(&l.fmt(Msg::UpdateCargoInstalled, &[("path", &exe.display())]));
        return Exit::Success;
    }
    let summary = release.summary();
    if !summary.is_empty() {
        print(&format!("\n{summary}\n"));
    }
    if !yes {
        if !io::stdin().is_terminal() {
            eprint(l, &l.text(Msg::UpdateNeedsYes));
            return Exit::Usage;
        }
        let mut err = io::stderr().lock();
        let _ = write!(err, "{} ", l.fmt(Msg::UpdatePrompt, &[("latest", &latest)]));
        let _ = err.flush();
        drop(err);
        let mut answer = String::new();
        let accepted = io::stdin().lock().read_line(&mut answer).is_ok()
            && matches!(
                answer.trim().to_lowercase().as_str(),
                "y" | "yes" | "s" | "si" | "sí"
            );
        if !accepted {
            print(&l.text(Msg::UpdateCancelled));
            return Exit::Success;
        }
    }
    let binary = match source.download(&transport, &release, update::TARGET) {
        Ok(b) => b,
        Err(e) => return fail(&e, &latest),
    };
    match update::install(&exe, &binary) {
        Ok(backup) => {
            print(&l.fmt(
                Msg::UpdateInstalled,
                &[
                    ("current", &update::VERSION),
                    ("latest", &latest),
                    ("path", &exe.display()),
                    ("backup", &backup.display()),
                ],
            ));
            Exit::Success
        }
        Err(e) => fail(&e, &latest),
    }
}

fn info(text: &str) {
    let mut err = io::stderr().lock();
    let _ = writeln!(err, "{text}");
}
