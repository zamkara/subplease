//! Embeds every `locales/<code>.txt` catalog into the binary, so adding a
//! translation needs only a new file (see .github/CONTRIBUTING.md).

use std::{env, fs, path::PathBuf};

fn main() {
    let dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
            .join("locales");
    println!("cargo::rerun-if-changed={}", dir.display());
    // The target triple names the matching release asset for self-updates.
    let target = env::var("TARGET").expect("cargo sets TARGET");
    println!("cargo::rustc-env=SUBPLEASE_TARGET={target}");
    let mut entries: Vec<(String, PathBuf)> = fs::read_dir(&dir)
        .expect("locales directory is readable")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .filter_map(|p| Some((p.file_stem()?.to_str()?.to_owned(), p)))
        .collect();
    entries.sort();
    let mut out = String::from(
        "/// Embedded catalogs as (locale code, source text), sorted by code.\npub const CATALOGS: &[(&str, &str)] = &[\n",
    );
    for (code, path) in &entries {
        assert!(
            code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "invalid locale file name: {code}.txt (use a BCP 47 tag such as pt-BR)"
        );
        println!("cargo::rerun-if-changed={}", path.display());
        out.push_str(&format!(
            "    ({code:?}, include_str!({:?})),\n",
            path.display().to_string()
        ));
    }
    out.push_str("];\n");
    let target =
        PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("catalogs.rs");
    fs::write(target, out).expect("OUT_DIR is writable");
}
