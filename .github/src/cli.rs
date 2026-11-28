//! Command-line grammar.
//!
//! ```text
//! subplease [options] <path>...
//! subplease config (show | path | set-key [--stdin] | unset-key | set-lang <code> | set-ui-lang <code> | set-update-check (on|off))
//! subplease languages
//! subplease (-h | --help | help)
//! subplease (-V | --version)
//! subplease (-U | --update) [-y | --yes]
//! ```
//!
//! `--ui-lang` is accepted with every command. `--` ends option parsing, so
//! `subplease -- config` processes a folder named `config`.

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOptions {
    pub paths: Vec<PathBuf>,
    pub lang: Option<String>,
    pub dry_run: bool,
    pub offline: bool,
    pub force: bool,
    pub accept_unverified: bool,
    pub verbose: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigCommand {
    Show,
    Path,
    SetKey { stdin: bool },
    UnsetKey,
    SetLang(String),
    SetUiLang(String),
    SetUpdateCheck(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Run(RunOptions),
    Config(ConfigCommand),
    Languages,
    Help,
    Version,
    /// Install the latest signed release (`-U`); `yes` skips the prompt.
    Update {
        yes: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
    pub command: Command,
    pub ui_lang: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageError {
    UnknownOption(String),
    MissingValue(String),
    MissingPath,
    UnexpectedArgument(String),
    InvalidUtf8,
    MissingConfigCommand,
    UnknownConfigCommand(String),
    MissingLanguage,
    ExpectedOnOff,
}

fn utf8(arg: &OsString) -> Result<&str, UsageError> {
    arg.to_str().ok_or(UsageError::InvalidUtf8)
}

/// Parse arguments (without the program name).
pub fn parse(args: &[OsString]) -> Result<Cli, UsageError> {
    let mut ui_lang = None;
    let mut run = RunOptions::default();
    let mut positional: Vec<OsString> = Vec::new();
    let mut flags: Vec<String> = Vec::new();
    let mut help = false;
    let mut version = false;
    let mut update = false;
    let mut yes = false;
    let mut options_done = false;
    let mut iter = args.iter();

    while let Some(arg) = iter.next() {
        if options_done {
            positional.push(arg.clone());
            continue;
        }
        let Some(text) = arg.to_str() else {
            // Non-UTF-8 arguments can only be paths.
            positional.push(arg.clone());
            continue;
        };
        if text == "--" {
            options_done = true;
            continue;
        }
        if !text.starts_with('-') || text == "-" {
            positional.push(arg.clone());
            continue;
        }
        let (name, inline) = match text.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_owned())),
            _ => (text, None),
        };
        let mut value = |name: &str| -> Result<String, UsageError> {
            match &inline {
                Some(v) => Ok(v.clone()),
                None => match iter.next() {
                    Some(v) => utf8(v).map(str::to_owned),
                    None => Err(UsageError::MissingValue(name.to_owned())),
                },
            }
        };
        match name {
            "-l" | "--lang" => run.lang = Some(value(name)?),
            "--ui-lang" => ui_lang = Some(value(name)?),
            "-n" | "--dry-run" => run.dry_run = true,
            "--offline" => run.offline = true,
            "--force" => run.force = true,
            "--accept-unverified" => run.accept_unverified = true,
            "-v" | "--verbose" => run.verbose = true,
            "-h" | "--help" => help = true,
            "-V" | "--version" => version = true,
            "-U" | "--update" => update = true,
            "-y" | "--yes" => yes = true,
            "--stdin" => flags.push(name.to_owned()),
            other => return Err(UsageError::UnknownOption(other.to_owned())),
        }
        if inline.is_some() && !matches!(name, "-l" | "--lang" | "--ui-lang") {
            return Err(UsageError::UnexpectedArgument(text.to_owned()));
        }
    }

    let command = if help {
        Command::Help
    } else if update {
        if let Some(extra) = positional.first() {
            return Err(UsageError::UnexpectedArgument(
                extra.to_string_lossy().into_owned(),
            ));
        }
        Command::Update { yes }
    } else if version {
        Command::Version
    } else {
        match positional.first().and_then(|a| a.to_str()) {
            Some("config") if !options_done_for(args) => {
                Command::Config(config_command(positional.get(1..).unwrap_or(&[]), &flags)?)
            }
            Some("languages") if !options_done_for(args) && positional.len() == 1 => {
                Command::Languages
            }
            Some("help") if positional.len() == 1 => Command::Help,
            _ => {
                if yes {
                    return Err(UsageError::UnknownOption("--yes".into()));
                }
                if let Some(flag) = flags.first() {
                    return Err(UsageError::UnknownOption(flag.clone()));
                }
                if positional.is_empty() {
                    return Err(UsageError::MissingPath);
                }
                run.paths = positional.into_iter().map(PathBuf::from).collect();
                Command::Run(run)
            }
        }
    };
    Ok(Cli { command, ui_lang })
}

/// Whether `--` appears before the first positional argument.
fn options_done_for(args: &[OsString]) -> bool {
    args.iter()
        .take_while(|a| a.to_str().is_none_or(|s| s.starts_with('-')))
        .any(|a| a == "--")
}

fn config_command(rest: &[OsString], flags: &[String]) -> Result<ConfigCommand, UsageError> {
    let words: Vec<&str> = rest.iter().map(utf8).collect::<Result<_, _>>()?;
    let stdin = flags.iter().any(|f| f == "--stdin");
    let command = match words.as_slice() {
        [] => return Err(UsageError::MissingConfigCommand),
        ["show"] => ConfigCommand::Show,
        ["path"] => ConfigCommand::Path,
        ["set-key"] => ConfigCommand::SetKey { stdin },
        ["unset-key"] => ConfigCommand::UnsetKey,
        ["set-lang"] | ["set-ui-lang"] => return Err(UsageError::MissingLanguage),
        ["set-update-check"] => return Err(UsageError::ExpectedOnOff),
        ["set-update-check", value] => {
            ConfigCommand::SetUpdateCheck(match value.to_ascii_lowercase().as_str() {
                "on" | "true" | "yes" => true,
                "off" | "false" | "no" => false,
                _ => return Err(UsageError::ExpectedOnOff),
            })
        }
        ["set-lang", code] => ConfigCommand::SetLang((*code).to_owned()),
        ["set-ui-lang", code] => ConfigCommand::SetUiLang((*code).to_owned()),
        [cmd] if !["show", "path", "set-key", "unset-key"].contains(cmd) => {
            return Err(UsageError::UnknownConfigCommand((*cmd).to_owned()));
        }
        [first, rest @ ..] => {
            let takes_value = matches!(*first, "set-lang" | "set-ui-lang" | "set-update-check");
            let extra = rest
                .get(usize::from(takes_value))
                .or(rest.first())
                .copied()
                .unwrap_or(first);
            return Err(UsageError::UnexpectedArgument(extra.to_owned()));
        }
    };
    if stdin && !matches!(command, ConfigCommand::SetKey { .. }) {
        return Err(UsageError::UnknownOption("--stdin".into()));
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Cli, UsageError> {
        parse(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn run_with_options() {
        let cli = p(&["--lang", "id", "--ui-lang=es", "-n", "-v", "a b", "[x]"]).unwrap();
        assert_eq!(cli.ui_lang.as_deref(), Some("es"));
        let Command::Run(r) = cli.command else {
            panic!()
        };
        assert_eq!(r.lang.as_deref(), Some("id"));
        assert!(r.dry_run && r.verbose && !r.force);
        assert_eq!(r.paths, [PathBuf::from("a b"), PathBuf::from("[x]")]);
    }

    #[test]
    fn errors() {
        assert_eq!(
            p(&["--lang"]),
            Err(UsageError::MissingValue("--lang".into()))
        );
        assert_eq!(
            p(&["--bogus", "."]),
            Err(UsageError::UnknownOption("--bogus".into()))
        );
        assert_eq!(p(&[]), Err(UsageError::MissingPath));
        assert_eq!(p(&["-v"]), Err(UsageError::MissingPath));
        assert_eq!(
            p(&["--force=yes", "."]),
            Err(UsageError::UnexpectedArgument("--force=yes".into()))
        );
        assert_eq!(p(&["config"]), Err(UsageError::MissingConfigCommand));
        assert_eq!(
            p(&["config", "nope"]),
            Err(UsageError::UnknownConfigCommand("nope".into()))
        );
        assert_eq!(p(&["config", "set-lang"]), Err(UsageError::MissingLanguage));
        assert_eq!(
            p(&["config", "show", "x"]),
            Err(UsageError::UnexpectedArgument("x".into()))
        );
        assert_eq!(
            p(&["--stdin", "."]),
            Err(UsageError::UnknownOption("--stdin".into()))
        );
    }

    #[test]
    fn subcommands() {
        assert_eq!(p(&["-U"]).unwrap().command, Command::Update { yes: false });
        assert_eq!(
            p(&["--update", "--yes"]).unwrap().command,
            Command::Update { yes: true }
        );
        assert_eq!(
            p(&["-U", "x"]),
            Err(UsageError::UnexpectedArgument("x".into()))
        );
        assert_eq!(
            p(&["config", "set-update-check", "off"]).unwrap().command,
            Command::Config(ConfigCommand::SetUpdateCheck(false))
        );
        assert_eq!(
            p(&["config", "set-update-check", "maybe"]),
            Err(UsageError::ExpectedOnOff)
        );
        assert_eq!(
            p(&["config", "set-key", "--stdin"]).unwrap().command,
            Command::Config(ConfigCommand::SetKey { stdin: true })
        );
        assert_eq!(
            p(&["--ui-lang", "es", "config", "set-lang", "auto"])
                .unwrap()
                .command,
            Command::Config(ConfigCommand::SetLang("auto".into()))
        );
        assert_eq!(p(&["languages"]).unwrap().command, Command::Languages);
        assert_eq!(
            p(&["--help", "--bogus-later-is-error"]),
            Err(UsageError::UnknownOption("--bogus-later-is-error".into()))
        );
        assert_eq!(p(&["-h"]).unwrap().command, Command::Help);
        assert_eq!(p(&["help"]).unwrap().command, Command::Help);
        assert_eq!(p(&["-V"]).unwrap().command, Command::Version);
        // `--` makes "config" a folder name.
        let Command::Run(r) = p(&["--", "config"]).unwrap().command else {
            panic!()
        };
        assert_eq!(r.paths, [PathBuf::from("config")]);
        let Command::Run(r) = p(&["--", "-weird"]).unwrap().command else {
            panic!()
        };
        assert_eq!(r.paths, [PathBuf::from("-weird")]);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_paths_are_accepted() {
        use std::os::unix::ffi::OsStringExt;
        let raw = OsString::from_vec(vec![b'v', 0xFF, b'.', b'm', b'k', b'v']);
        let Command::Run(r) = parse(std::slice::from_ref(&raw)).unwrap().command else {
            panic!()
        };
        assert_eq!(r.paths, [PathBuf::from(raw)]);
    }
}
