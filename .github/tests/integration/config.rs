//! Config auto-creation, key handling and language settings.

use crate::common::{Runner, read, tempdir, text};
use std::fs;

#[test]
fn config_is_created_private_and_key_is_never_printed() {
    let r = Runner::new("cfg");
    let out = r.run(&["config", "show"]);
    assert_eq!(out.status.code(), Some(0));
    let (stdout, stderr) = text(&out);
    assert!(stderr.contains("Created config file"), "{stderr}");
    assert!(stdout.contains("API key:              not set"), "{stdout}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(r.config_path()).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let dir = r.config_path().parent().unwrap().to_path_buf();
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    let out = r.run_with_stdin(&["config", "set-key", "--stdin"], "first-secret-key\n");
    assert_eq!(out.status.code(), Some(0), "{:?}", text(&out));
    assert!(read(&r.config_path()).contains("api_key = \"first-secret-key\""));
    // Replace it (stdin not a terminal: no prompt needed).
    let out = r.run_with_stdin(&["config", "set-key"], "second-secret-key\n");
    assert_eq!(out.status.code(), Some(0));
    let config = read(&r.config_path());
    assert!(config.contains("second-secret-key") && !config.contains("first-secret-key"));

    let (stdout, stderr) = text(&r.run(&["config", "show"]));
    assert!(stdout.contains("API key:              stored"));
    assert!(!stdout.contains("second-secret-key") && !stderr.contains("second-secret-key"));
    let shown = text(
        &r.clone_env("SUBPLEASE_API_KEY", "env-secret")
            .run(&["config", "show"]),
    )
    .0;
    assert!(shown.contains("provided by SUBPLEASE_API_KEY") && !shown.contains("env-secret"));

    let out = r.run_with_stdin(&["config", "set-key"], "bad key with spaces\n");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        read(&r.config_path()).contains("second-secret-key"),
        "a bad key must not overwrite"
    );
    let out = r.run_with_stdin(&["config", "set-key"], "\n");
    assert_eq!(out.status.code(), Some(2));

    assert_eq!(r.run(&["config", "unset-key"]).status.code(), Some(0));
    assert!(!read(&r.config_path()).contains("second-secret-key"));
}

#[test]
fn legacy_key_is_migrated_without_being_shown() {
    let r = Runner::new("legacy");
    let dir = r.config_path().parent().unwrap().to_path_buf();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("api-key"), "legacy-secret-1\n").unwrap();
    let out = r.run(&["config", "show"]);
    let (stdout, stderr) = text(&out);
    assert!(stderr.contains("Imported the API key"), "{stderr}");
    assert!(!stdout.contains("legacy-secret-1") && !stderr.contains("legacy-secret-1"));
    assert!(read(&r.config_path()).contains("legacy-secret-1"));
}

#[test]
fn language_settings_are_validated_and_persisted() {
    let r = Runner::new("lang");
    let out = r.run(&["config", "set-lang", "Indonesian"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(read(&r.config_path()).contains("language = \"id\""));
    assert!(
        text(&r.run(&["config", "show"]))
            .0
            .contains("Subtitle language:    id (effective: Indonesian (id))")
    );
    assert_eq!(
        r.run(&["config", "set-lang", "auto"]).status.code(),
        Some(0)
    );
    assert!(read(&r.config_path()).contains("language = \"auto\""));
    assert_eq!(
        r.run(&["config", "set-ui-lang", "es_MX"]).status.code(),
        Some(0)
    );
    assert!(read(&r.config_path()).contains("ui_language = \"es\""));
    assert_eq!(
        r.run(&["config", "set-ui-lang", "id"]).status.code(),
        Some(2)
    );
}

#[test]
fn hand_edited_config_with_invalid_language_is_an_error_for_runs() {
    let r = Runner::new("badlang");
    fs::create_dir_all(r.config_path().parent().unwrap()).unwrap();
    fs::write(
        r.config_path(),
        "language = \"qq\"\nui_language = \"zz\"\nextra = \"kept\"\n",
    )
    .unwrap();
    let dir = tempdir("badlang-v");
    let out = r.run(&["--offline", dir.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out)
            .1
            .contains("\"qq\" is not a supported subtitle language")
    );
    // The config can still be repaired, and unknown lines survive.
    assert_eq!(
        r.run(&["config", "set-ui-lang", "auto"]).status.code(),
        Some(0)
    );
    assert!(read(&r.config_path()).contains("extra = \"kept\""));
}

#[cfg(unix)]
#[test]
fn loose_config_permissions_are_tightened() {
    use std::os::unix::fs::PermissionsExt;
    let r = Runner::new("perm");
    r.run(&["config", "path"]);
    fs::set_permissions(r.config_path(), fs::Permissions::from_mode(0o644)).unwrap();
    let (_, stderr) = text(&r.run(&["config", "show"]));
    assert!(stderr.contains("Restricted permissions"), "{stderr}");
    assert_eq!(
        fs::metadata(r.config_path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

impl Runner {
    fn clone_env(&self, k: &str, v: &str) -> Runner {
        let mut env = self.env.clone();
        env.push((k.into(), v.into()));
        Runner {
            config_home: self.config_home.clone(),
            env,
        }
    }
}
