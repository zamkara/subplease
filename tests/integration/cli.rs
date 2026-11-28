//! Command grammar, exit statuses and interface localization.

use crate::common::{Runner, plain_video, tempdir, text};
use std::fs;

#[test]
fn help_works_offline_without_key_or_config() {
    let r = Runner::new("help");
    let out = r.run(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let (stdout, stderr) = text(&out);
    assert!(stdout.contains("Usage:"), "{stdout}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(!r.config_path().exists(), "help must not create config");
    assert_eq!(r.run(&["-V"]).status.code(), Some(0));
    assert!(text(&r.run(&["--version"])).0.starts_with("subplease "));
}

#[test]
fn usage_errors_exit_2_with_actionable_message() {
    let r = Runner::new("usage");
    for (args, expect) in [
        (vec!["--bogus", "."], "unknown option --bogus"),
        (vec!["--lang"], "option --lang needs a value"),
        (vec![], "no video file or folder given"),
        (
            vec!["--lang", "klingon", "."],
            "\"klingon\" is not a supported subtitle language",
        ),
        (
            vec!["--ui-lang", "xx", "."],
            "\"xx\" is not an available interface language",
        ),
        (
            vec!["config", "frobnicate"],
            "unknown config command frobnicate",
        ),
        (
            vec!["config", "set-lang", "zz"],
            "\"zz\" is not a supported subtitle language",
        ),
    ] {
        let out = r.run(&args);
        let (_, stderr) = text(&out);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(expect), "{args:?}: {stderr}");
    }
}

#[test]
fn bad_paths_exit_2() {
    let dir = tempdir("badpath");
    let r = Runner::new("badpath");
    let missing = dir.join("nope");
    let out = r.run(&[missing.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out).1.contains("cannot read"));
    let notes = dir.join("notes.txt");
    fs::write(&notes, "x").unwrap();
    let out = r.run(&[notes.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out).1.contains("is not a supported video file"));
}

#[test]
fn empty_folder_reports_zero_with_explanation() {
    let dir = tempdir("empty");
    let out = Runner::new("empty").run(&["--offline", dir.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0));
    let (stdout, stderr) = text(&out);
    assert!(
        stderr.contains("No supported video files found"),
        "{stderr}"
    );
    assert!(stdout.contains("0 video(s) scanned"), "{stdout}");
}

#[test]
fn interface_language_precedence() {
    let r = Runner::new("ui").env("LANG", "es_ES.UTF-8");
    assert!(
        text(&r.run(&["--help"])).0.contains("Uso:"),
        "locale selects Spanish"
    );
    let r = r.env("LC_ALL", "en_US.UTF-8");
    assert!(
        text(&r.run(&["--help"])).0.contains("Usage:"),
        "LC_ALL wins over LANG"
    );
    assert!(
        text(&r.run(&["--ui-lang", "es", "--help"]))
            .0
            .contains("Uso:"),
        "--ui-lang wins"
    );
    let r = Runner::new("ui2").env("LANG", "xh_ZA.UTF-8");
    assert!(
        text(&r.run(&["--help"])).0.contains("Usage:"),
        "unsupported locale falls back"
    );
    // Config beats locale.
    let r = Runner::new("ui3").env("LANG", "en_US.UTF-8");
    assert_eq!(
        r.run(&["config", "set-ui-lang", "es"]).status.code(),
        Some(0)
    );
    assert!(text(&r.run(&["--help"])).0.contains("Uso:"));
    assert!(
        text(&r.run(&["--ui-lang", "auto", "--help"]))
            .0
            .contains("Usage:")
    );
    // Spanish errors.
    let out = r.run(&["--bogus", "."]);
    assert!(text(&out).1.contains("opción desconocida"));
}

#[test]
fn subtitle_and_ui_languages_are_independent() {
    let dir = tempdir("indep");
    fs::write(dir.join("Show S01E01.mkv"), plain_video(60_000)).unwrap();
    let r = Runner::new("indep").env("LANG", "es_ES.UTF-8");
    let out = r.run(&["--offline", "--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert!(
        stderr.contains("Idioma de los subtítulos: Indonesian (id)"),
        "{stderr}"
    );
    assert!(stdout.contains("[sin resolver]"), "{stdout}");
}

#[test]
fn languages_command_lists_both_kinds() {
    let out = Runner::new("langs").run(&["languages"]);
    let (stdout, _) = text(&out);
    assert!(stdout.contains("id\tIndonesian (indonesian)"));
    assert!(stdout.contains("pt-BR\tBrazilian Portuguese (brazilian_portuguese)"));
    assert!(stdout.contains("es\tSpanish"));
}
