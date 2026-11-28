//! Discovery: odd names, symlinks, hidden files, unreadable files.

use crate::common::{Runner, plain_video, tempdir, text};
use std::fs;

#[test]
fn odd_names_hidden_files_and_extensions() {
    let dir = tempdir("names");
    let sub = dir.join("[Group] Ünïcode & Spaces (2024)");
    fs::create_dir_all(&sub).unwrap();
    fs::write(
        sub.join("[Group] Ünïcode & Spaces - S01E01 [1080p].MKV"),
        plain_video(60_000),
    )
    .unwrap();
    fs::write(sub.join("notes.txt"), "x").unwrap();
    fs::write(sub.join("sample.mkv"), plain_video(10_000)).unwrap();
    fs::create_dir_all(dir.join(".hidden")).unwrap();
    fs::write(
        dir.join(".hidden").join("Secret S01E01.mkv"),
        plain_video(60_000),
    )
    .unwrap();
    fs::write(
        sub.join(".[Group] Ünïcode & Spaces - S01E01 [1080p].id.srt.subplease-tmp"),
        "stale",
    )
    .unwrap();

    let out = Runner::new("names").run(&["--offline", "--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert!(stdout.contains("1 video(s) scanned"), "{stdout}");
    assert!(
        stdout.contains("Ünïcode & Spaces - S01E01 [1080p].MKV"),
        "{stdout}"
    );
    assert!(stderr.contains("Skipped sample file"), "{stderr}");
    assert!(stderr.contains("Removed a temporary file"), "{stderr}");
    assert!(!stdout.contains("Secret"));
}

#[cfg(unix)]
#[test]
fn symlinks_cycles_and_outside_targets() {
    use std::os::unix::fs::symlink;
    let dir = tempdir("links");
    let inside = dir.join("inside");
    fs::create_dir_all(&inside).unwrap();
    fs::write(inside.join("Show S01E01.mkv"), plain_video(60_000)).unwrap();
    symlink(&dir, inside.join("loop")).unwrap();
    let outside = tempdir("links-outside");
    fs::write(outside.join("Other S01E01.mkv"), plain_video(60_000)).unwrap();
    symlink(&outside, dir.join("elsewhere")).unwrap();
    symlink(
        inside.join("Show S01E01.mkv"),
        dir.join("Linked S01E02.mkv"),
    )
    .unwrap();
    symlink(dir.join("missing.mkv"), dir.join("Dangling S01E03.mkv")).unwrap();

    let out = Runner::new("links").run(&["--offline", "--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert!(stdout.contains("2 video(s) scanned"), "{stdout}\n{stderr}");
    assert!(
        stderr.contains("points outside the target folder"),
        "{stderr}"
    );
    assert!(stderr.contains("Dangling S01E03.mkv"), "{stderr}");
    assert!(!stdout.contains("Other S01E01"));
    // Running from another working directory with a relative path works.
    let out = Runner::new("links-rel")
        .command(&["--offline", "--lang", "id", "inside"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(text(&out).0.contains("1 video(s) scanned"));
}

#[cfg(unix)]
#[test]
fn unreadable_video_and_subtitle_are_reported() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempdir("unreadable");
    let video = dir.join("Show S01E01.mkv");
    fs::write(&video, plain_video(60_000)).unwrap();
    let sub = dir.join("Show S01E01.id.srt");
    fs::write(&sub, "1\n00:00:01,000 --> 00:00:02,000\nx\n").unwrap();
    fs::set_permissions(&video, fs::Permissions::from_mode(0o000)).unwrap();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = fs::read(&video).is_ok(); // running as root
    let out = Runner::new("unreadable").run(&["--offline", "--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    fs::set_permissions(&video, fs::Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o644)).unwrap();
    if readable_anyway {
        return;
    }
    assert!(stderr.contains("Could not fully read"), "{stderr}");
    assert!(stdout.contains("cannot be read"), "{stdout}");
    assert_eq!(out.status.code(), Some(4));
}

#[test]
fn single_file_target_with_brackets() {
    let dir = tempdir("single");
    let video = dir.join("[SubsPlease] Frieren - 07 (1080p) [ABCD1234].mkv");
    fs::write(&video, plain_video(60_000)).unwrap();
    fs::write(
        dir.join("[SubsPlease] Frieren - 08 (1080p) [ABCD1234].mkv"),
        plain_video(60_000),
    )
    .unwrap();
    let out = Runner::new("single").run(&["--offline", "--lang", "id", video.to_str().unwrap()]);
    assert!(text(&out).0.contains("1 video(s) scanned"));
}
