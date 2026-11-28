//! `subplease -U` against a mock GitHub API with a test signing key.

use crate::common::{MockApi, Response, Runner, tempdir, text};
use graviola::signing::eddsa::Ed25519SigningKey;
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use subplease::update::{TARGET, sha256_hex};

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let b = |i: usize| u32::from(c.get(i).copied().unwrap_or(0));
        let n = (b(0) << 16) | (b(1) << 8) | b(2);
        for i in 0..4 {
            let idx = ((n >> (18 - 6 * i)) & 63) as usize;
            out.push(if i <= c.len() {
                char::from(T[idx])
            } else {
                '='
            });
        }
    }
    out
}

struct Setup {
    api: MockApi,
    runner: Runner,
    exe: PathBuf,
}

enum Tamper {
    None,
    OtherKey,
    WrongChecksum,
}

/// A release `tag` whose asset is a copy of this test binary, signed with a
/// test key that the runner trusts (via the loopback-only test override).
fn setup(tag: &str, tamper: Tamper) -> Setup {
    let trusted = Ed25519SigningKey::generate().unwrap();
    let signer = match tamper {
        Tamper::OtherKey => Ed25519SigningKey::generate().unwrap(),
        _ => Ed25519SigningKey::from_bytes(&trusted.as_seed()).unwrap(),
    };
    let binary = fs::read(env!("CARGO_BIN_EXE_subplease")).unwrap();
    let ext = if TARGET.contains("windows") {
        ".exe"
    } else {
        ""
    };
    let name = format!("subplease-{tag}-{TARGET}{ext}");
    let listed = match tamper {
        Tamper::WrongChecksum => sha256_hex(b"something else"),
        _ => sha256_hex(&binary),
    };
    let sums = format!("{listed}  {name}\n");
    let sig = b64(&signer.sign(sums.as_bytes()));

    let api = MockApi::start();
    let release = format!(
        r###"{{"tag_name":"{tag}","body":"## Added\n- Faster subtitles\n\n## Build\n- internal","assets":[
            {{"name":"{name}","browser_download_url":"{base}/dl/bin"}},
            {{"name":"SHA256SUMS","browser_download_url":"{base}/dl/sums"}},
            {{"name":"SHA256SUMS.sig","browser_download_url":"{base}/dl/sig"}}]}}"###,
        base = api.base
    );
    api.route(
        "/repos/zamkara/subplease/releases/latest",
        vec![Response::json(&release)],
    );
    api.route("/dl/bin", vec![Response::zip(binary)]);
    api.route("/dl/sums", vec![Response::zip(sums.into_bytes())]);
    api.route("/dl/sig", vec![Response::zip(sig.into_bytes())]);

    let dir = tempdir("update").join("bin");
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(format!("subplease{ext}"));
    fs::copy(env!("CARGO_BIN_EXE_subplease"), &exe).unwrap();
    let runner = Runner::new("update")
        .env("SUBPLEASE_UPDATE_URL", &api.base)
        .env(
            "SUBPLEASE_UPDATE_KEYS",
            &b64(&trusted.public_key().as_bytes()),
        );
    Setup { api, runner, exe }
}

#[test]
fn installs_a_signed_newer_release() {
    let s = setup("v99.0.0", Tamper::None);
    let out = s
        .runner
        .command_for(&s.exe, &["-U", "--yes"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("subplease 99.0.0 is available"), "{stdout}");
    assert!(
        stdout.contains("- Faster subtitles") && !stdout.contains("internal"),
        "{stdout}"
    );
    assert!(stdout.contains("Updated subplease"), "{stdout}");
    let backup = s.exe.with_file_name(format!(
        "{}.old",
        s.exe.file_name().unwrap().to_string_lossy()
    ));
    assert!(backup.exists());
    let after = s
        .runner
        .command_for(&s.exe, &["--version"])
        .output()
        .unwrap();
    assert!(after.status.success());
}

#[test]
fn rejects_untrusted_signature_and_bad_checksum() {
    for (tamper, expect) in [
        (Tamper::OtherKey, "not signed by a trusted key"),
        (Tamper::WrongChecksum, "does not match its signed checksum"),
    ] {
        let s = setup("v99.0.0", tamper);
        let before = fs::read(&s.exe).unwrap();
        let out = s
            .runner
            .command_for(&s.exe, &["-U", "-y"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let (stdout, stderr) = text(&out);
        assert_eq!(out.status.code(), Some(1), "{stdout}\n{stderr}");
        assert!(stderr.contains(expect), "{stderr}");
        assert_eq!(
            fs::read(&s.exe).unwrap(),
            before,
            "nothing may be installed"
        );
        assert!(
            !s.api
                .requests()
                .iter()
                .any(|r| r.path == "/dl/bin" && matches!(expect, "not signed by a trusted key"))
        );
    }
}

#[test]
fn up_to_date_and_confirmation_rules() {
    let s = setup("v0.0.1", Tamper::None);
    let out = s
        .runner
        .command_for(&s.exe, &["-U"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out).0.contains("is the latest version"));

    let s = setup("v99.0.0", Tamper::None);
    let out = s
        .runner
        .command_for(&s.exe, &["-U"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "no terminal and no --yes");
    assert!(text(&out).1.contains("--yes"));
    assert!(!s.api.requests().iter().any(|r| r.path.starts_with("/dl/")));
}
