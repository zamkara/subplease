//! End-to-end runs against fixture videos and a mock SubSource API.

use crate::common::*;
use std::fs;
use std::path::{Path, PathBuf};

const EP: i64 = 23 * 60_000;

fn judas_folder(root: &Path) -> PathBuf {
    let dir =
        root.join("[Judas] Witch Hat Atelier (Season 1) [1080p][HEVC x265 10bit][Multi-Subs]");
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn judas_name(ep: u32) -> String {
    let v = if ep == 7 { "v2" } else { "" };
    format!("[Judas] Witch Hat Atelier - S01E{ep:02}{v}")
}

/// The real regression: 13 Judas episodes with embedded English tracks and
/// Indonesian subtitles that are all one second late. The first run must
/// retime all 13 (keeping originals); the second must verify all 13 and
/// change nothing.
#[test]
fn witch_hat_atelier_one_second_offset_is_fixed_then_stable() {
    let root = tempdir("wha-offset");
    let dir = judas_folder(&root);
    for ep in 1..=13u32 {
        let cues = dialogue(1000 + u64::from(ep), EP);
        fs::write(
            dir.join(format!("{}.mkv", judas_name(ep))),
            video_with_track(&cues, EP),
        )
        .unwrap();
        fs::write(
            dir.join(format!("{}.id.srt", judas_name(ep))),
            srt(&translated(&cues, u64::from(ep), 1_000), "Baris"),
        )
        .unwrap();
    }
    let r = Runner::new("wha-offset");
    let out = r.run(&["--offline", "--lang", "id", root.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    assert_eq!(stdout.matches("[retimed]").count(), 13, "{stdout}");
    assert!(
        stdout.contains("fixed (retimed or replaced):   13"),
        "{stdout}"
    );
    for ep in 1..=13u32 {
        let fixed = read(&dir.join(format!("{}.id.srt", judas_name(ep))));
        let original = read(&dir.join(format!("{}.id.srt.orig", judas_name(ep))));
        assert_ne!(fixed, original);
        // Text is preserved; only timestamps moved.
        let text_lines = |s: &str| {
            s.lines()
                .filter(|l| l.starts_with("Baris"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(text_lines(&fixed), text_lines(&original));
    }
    let snapshot: Vec<String> = (1..=13)
        .map(|ep| read(&dir.join(format!("{}.id.srt", judas_name(ep)))))
        .collect();

    let out = r.run(&["--offline", "--lang", "id", root.to_str().unwrap()]);
    let (stdout, _) = text(&out);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout.matches("[verified]").count(), 13, "{stdout}");
    assert!(stdout.contains("verified:                      13"));
    let again: Vec<String> = (1..=13)
        .map(|ep| read(&dir.join(format!("{}.id.srt", judas_name(ep)))))
        .collect();
    assert_eq!(snapshot, again, "second run must not modify files");
    assert!(
        !dir.join(format!("{}.id.srt.orig.2", judas_name(1)))
            .exists()
    );
}

fn search_json(id: u64, title: &str, kind: &str, season: Option<u32>) -> String {
    let season = season.map_or("null".to_owned(), |s| s.to_string());
    format!(
        r#"{{"success":true,"data":[{{"movieId":{id},"title":"{title}","type":"{kind}","season":{season},"releaseYear":2025}}]}}"#
    )
}

fn listing_json(entries: &[(u64, &str)]) -> String {
    let items: Vec<String> = entries
        .iter()
        .map(|(id, release)| {
            format!(r#"{{"subtitleId":{id},"language":"indonesian","releaseInfo":["{release}"]}}"#)
        })
        .collect();
    format!(
        r#"{{"success":true,"data":[{}],"pagination":{{"page":1,"pages":1}}}}"#,
        items.join(",")
    )
}

/// Downloads for all 13 episodes: a season pack (late by one second) plus
/// a single-episode archive. Every installed file must be synchronized and
/// the second run must not contact the API at all.
#[test]
fn witch_hat_atelier_season_pack_download() {
    let root = tempdir("wha-dl");
    let dir = judas_folder(&root);
    let mut pack: Vec<(String, Vec<u8>)> = Vec::new();
    for ep in 1..=13u32 {
        let cues = dialogue(2000 + u64::from(ep), EP);
        fs::write(
            dir.join(format!("{}.mkv", judas_name(ep))),
            video_with_track(&cues, EP),
        )
        .unwrap();
        if ep != 7 {
            pack.push((
                format!("Witch Hat Atelier - {ep:02}.srt"),
                srt(&translated(&cues, u64::from(ep) + 50, 1_000), "Baris").into_bytes(),
            ));
        }
    }
    let e07 = srt(&translated(&dialogue(2007, EP), 77, 0), "Baris");
    let entries: Vec<(&str, &[u8])> = pack
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    let api = MockApi::start();
    api.route(
        "/movies/search",
        vec![Response::json(&search_json(
            42,
            "Witch Hat Atelier",
            "tvseries",
            Some(1),
        ))],
    );
    api.route(
        "/subtitles?movieId=42",
        vec![Response::json(&listing_json(&[
            (501, "[Judas] Witch Hat Atelier - S01E07v2"),
            (500, "Witch Hat Atelier S01 Batch"),
        ]))],
    );
    api.route(
        "/subtitles/500/download",
        vec![Response::zip(zip(&entries, true))],
    );
    api.route(
        "/subtitles/501/download",
        vec![Response::zip(zip(
            &[("[Judas] Witch Hat Atelier - S01E07v2.srt", e07.as_bytes())],
            false,
        ))],
    );

    let r = Runner::new("wha-dl").api(&api);
    let out = r.run(&["--lang", "id", root.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    assert_eq!(
        stdout.matches("[downloaded]").count(),
        13,
        "{stdout}\n{stderr}"
    );
    let requests = api.requests();
    assert!(
        requests
            .iter()
            .all(|q| q.api_key.as_deref() == Some("test-key-123"))
    );
    assert_eq!(
        requests
            .iter()
            .filter(|q| q.path.contains("/download"))
            .count(),
        2,
        "each archive downloaded once: {requests:?}"
    );
    assert!(!stdout.contains("test-key-123") && !stderr.contains("test-key-123"));

    let before = api.requests().len();
    let out = r.run(&["--lang", "id", root.to_str().unwrap()]);
    let (stdout, _) = text(&out);
    assert_eq!(stdout.matches("[verified]").count(), 13, "{stdout}");
    assert_eq!(
        api.requests().len(),
        before,
        "verified videos need no API calls"
    );
}

/// Modern Family S01E02 regression: the season pack's E02 entry is really
/// another episode with the same length. The video has no reference track.
fn modern_family(
    tag: &str,
    include_singles: bool,
    extra_args: &[&str],
) -> (std::process::Output, PathBuf, MockApi) {
    let dir = tempdir(tag).join("Modern Family Season 1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("Modern.Family.S01E02.720p.BluRay.x264-DEMAND.mkv"),
        plain_video(EP),
    )
    .unwrap();
    let e02 = dialogue(102, EP);
    let e03 = dialogue(103, EP);
    let pack_entries: Vec<(String, String)> = vec![
        (
            "Modern.Family.S01E01.srt".into(),
            srt(&translated(&dialogue(101, EP), 1, 0), "a"),
        ),
        (
            "Modern.Family.S01E02.srt".into(),
            srt(&translated(&e03, 2, 0), "wrong"),
        ),
        (
            "Modern.Family.S01E03.srt".into(),
            srt(&translated(&e03, 3, 0), "c"),
        ),
    ];
    let pack: Vec<(&str, &[u8])> = pack_entries
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_bytes()))
        .collect();
    let api = MockApi::start();
    api.route(
        "/movies/search",
        vec![Response::json(&search_json(
            7,
            "Modern Family",
            "tvseries",
            Some(1),
        ))],
    );
    let mut listings = vec![(900, "Modern.Family.S01.720p.BluRay.x264-DEMAND")];
    if include_singles {
        listings.push((901, "Modern.Family.S01E02.HDTV.x264-LOL"));
        listings.push((902, "Modern.Family.S01E02.WEB-DL"));
    }
    api.route(
        "/subtitles?movieId=7",
        vec![Response::json(&listing_json(&listings))],
    );
    api.route(
        "/subtitles/900/download",
        vec![Response::zip(zip(&pack, true))],
    );
    let single_a = srt(&translated(&e02, 11, 0), "right");
    let single_b = srt(&translated(&e02, 12, 900), "right");
    api.route(
        "/subtitles/901/download",
        vec![Response::zip(zip(
            &[("Modern.Family.S01E02.HDTV.srt", single_a.as_bytes())],
            false,
        ))],
    );
    api.route(
        "/subtitles/902/download",
        vec![Response::zip(zip(
            &[("Modern Family 1x02.srt", single_b.as_bytes())],
            false,
        ))],
    );
    let mut args = vec!["--lang", "id"];
    args.extend_from_slice(extra_args);
    let path = dir.to_str().unwrap().to_owned();
    args.push(&path);
    let out = Runner::new(tag).api(&api).run(&args);
    (out, dir, api)
}

#[test]
fn modern_family_wrong_pack_entry_is_rejected() {
    let (out, dir, _) = modern_family("mf-singles", true, &[]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("[downloaded]") && stdout.contains("content confirmed by"),
        "{stdout}"
    );
    let installed = read(&dir.join("Modern.Family.S01E02.720p.BluRay.x264-DEMAND.id.srt"));
    assert!(
        installed.contains("right") && !installed.contains("wrong"),
        "the pack's wrong entry was installed"
    );
}

#[test]
fn modern_family_pack_only_is_not_claimed_as_success() {
    let (out, dir, _) = modern_family("mf-pack", false, &[]);
    let (stdout, _) = text(&out);
    assert_eq!(out.status.code(), Some(4), "{stdout}");
    assert!(
        stdout.contains("[unresolved]") && stdout.contains("--accept-unverified"),
        "{stdout}"
    );
    assert!(stdout.contains("unresolved:                    1"));
    assert!(
        !dir.join("Modern.Family.S01E02.720p.BluRay.x264-DEMAND.id.srt")
            .exists()
    );

    let (out, _, _) = modern_family("mf-pack-accept", false, &["--accept-unverified"]);
    let (stdout, _) = text(&out);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        stdout.contains("UNVERIFIED") && stdout.contains("are not verified"),
        "{stdout}"
    );
}

/// An existing subtitle for the wrong episode is replaced by a verified
/// download and kept as a backup.
#[test]
fn wrong_existing_subtitle_is_replaced_with_backup() {
    let dir = tempdir("replace");
    let cues = dialogue(31, EP);
    fs::write(dir.join("Show S02E05.mkv"), video_with_track(&cues, EP)).unwrap();
    let wrong = srt(&translated(&dialogue(32, EP), 1, 0), "wrong");
    fs::write(dir.join("Show S02E05.id.srt"), &wrong).unwrap();
    let api = MockApi::start();
    api.route(
        "/movies/search",
        vec![Response::json(&search_json(3, "Show", "tvseries", Some(2)))],
    );
    api.route(
        "/subtitles?movieId=3",
        vec![Response::json(&listing_json(&[(70, "Show.S02E05.WEB")]))],
    );
    let right = srt(&translated(&cues, 5, 0), "right");
    api.route(
        "/subtitles/70/download",
        vec![Response::zip(zip(
            &[("Show.S02E05.srt", right.as_bytes())],
            false,
        ))],
    );
    let out = Runner::new("replace")
        .api(&api)
        .run(&["--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("[replaced]"), "{stdout}");
    assert!(read(&dir.join("Show S02E05.id.srt")).contains("right"));
    assert_eq!(read(&dir.join("Show S02E05.id.srt.orig")), wrong);
}

/// A wrong existing subtitle with no verified replacement stays untouched
/// and is reported, with a nonzero exit.
#[test]
fn wrong_existing_subtitle_without_replacement_is_left_alone() {
    let dir = tempdir("mismatch");
    fs::write(
        dir.join("Show S02E06.mkv"),
        video_with_track(&dialogue(41, EP), EP),
    )
    .unwrap();
    let wrong = srt(&translated(&dialogue(42, EP), 1, 0), "wrong");
    fs::write(dir.join("Show S02E06.id.srt"), &wrong).unwrap();
    let out = Runner::new("mismatch").run(&["--offline", "--lang", "id", dir.to_str().unwrap()]);
    let (stdout, _) = text(&out);
    assert_eq!(out.status.code(), Some(4));
    assert!(stdout.contains("does not match this video"), "{stdout}");
    assert_eq!(read(&dir.join("Show S02E06.id.srt")), wrong);
    assert!(!dir.join("Show S02E06.id.srt.orig").exists());
}

#[test]
fn rate_limit_is_honoured_then_succeeds() {
    let dir = tempdir("429");
    let cues = dialogue(51, EP);
    fs::write(dir.join("Show S01E01.mkv"), video_with_track(&cues, EP)).unwrap();
    let api = MockApi::start();
    api.route(
        "/movies/search",
        vec![
            Response::status(429, r#"{"message":"slow down"}"#).with_header("retry-after", "1"),
            Response::json(&search_json(3, "Show", "tvseries", Some(1))),
        ],
    );
    api.route(
        "/subtitles?movieId=3",
        vec![Response::json(&listing_json(&[(80, "Show.S01E01")]))],
    );
    api.route(
        "/subtitles/80/download",
        vec![Response::zip(zip(
            &[(
                "Show.S01E01.srt",
                srt(&translated(&cues, 1, 0), "x").as_bytes(),
            )],
            false,
        ))],
    );
    let out = Runner::new("429")
        .api(&api)
        .run(&["--lang", "id", dir.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{:?}", text(&out));
    assert_eq!(
        api.requests()
            .iter()
            .filter(|q| q.path.starts_with("/movies/search"))
            .count(),
        2
    );
}

#[test]
fn rejected_and_missing_keys_exit_3() {
    let dir = tempdir("keys");
    fs::write(dir.join("Show S01E01.mkv"), plain_video(EP)).unwrap();
    let api = MockApi::start();
    api.route("/movies/search", vec![Response::status(401, r#"{"error":"Invalid API key","message":"The provided API key test-key-123 is invalid"}"#)]);
    let out = Runner::new("rejected")
        .api(&api)
        .run(&["--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(3), "{stdout}\n{stderr}");
    assert!(stderr.contains("rejected the API key"), "{stderr}");
    assert!(
        !stdout.contains("test-key-123") && !stderr.contains("test-key-123"),
        "key leaked"
    );

    let out = Runner::new("nokey").run(&["--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(3));
    assert!(
        stderr.contains("no SubSource API key") && stdout.contains("no API key is configured"),
        "{stdout}\n{stderr}"
    );
}

#[test]
fn malformed_api_data_and_archives_are_reported() {
    let dir = tempdir("malformed");
    fs::write(
        dir.join("Show S01E01.mkv"),
        video_with_track(&dialogue(61, EP), EP),
    )
    .unwrap();
    fs::write(dir.join("Other S01E01.mkv"), plain_video(EP)).unwrap();
    let api = MockApi::start();
    api.route(
        "/movies/search?searchType=text&q=Show",
        vec![Response::json(&search_json(3, "Show", "tvseries", Some(1)))],
    );
    api.route(
        "/movies/search?searchType=text&q=Other",
        vec![Response {
            content_type: "text/html",
            ..Response::json("<html>oops</html>")
        }],
    );
    api.route(
        "/subtitles?movieId=3",
        vec![Response::json(&listing_json(&[
            (90, "Show.S01E01"),
            (91, "Show.S01E01.WEB"),
        ]))],
    );
    api.route(
        "/subtitles/90/download",
        vec![Response::zip(b"PK\x03\x04 not really a zip".to_vec())],
    );
    api.route(
        "/subtitles/91/download",
        vec![Response::zip(b"Rar!\x1a\x07\x00rest".to_vec())],
    );
    let out =
        Runner::new("malformed")
            .api(&api)
            .run(&["-v", "--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(4), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("unexpected response from SubSource"),
        "{stdout}"
    );
    assert!(
        stderr.contains("damaged or not a ZIP")
            && stderr.contains("RAR archives are not supported"),
        "{stderr}"
    );
    assert!(
        stdout.contains("no subtitle for S01E01 was found"),
        "{stdout}"
    );
}

#[test]
fn interrupted_download_is_retried_then_reported() {
    let dir = tempdir("interrupted");
    let cues = dialogue(71, EP);
    fs::write(dir.join("Show S01E01.mkv"), video_with_track(&cues, EP)).unwrap();
    let api = MockApi::start();
    api.route(
        "/movies/search",
        vec![Response::json(&search_json(3, "Show", "tvseries", Some(1)))],
    );
    api.route(
        "/subtitles?movieId=3",
        vec![Response::json(&listing_json(&[(95, "Show.S01E01")]))],
    );
    let good = zip(
        &[(
            "Show.S01E01.srt",
            srt(&translated(&cues, 1, 0), "x").as_bytes(),
        )],
        true,
    );
    let broken = Response {
        truncate: true,
        ..Response::zip(good.clone())
    };
    api.route("/subtitles/95/download", vec![broken, Response::zip(good)]);
    let out = Runner::new("interrupted")
        .api(&api)
        .run(&["--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("[downloaded]"));
    assert_eq!(
        api.requests()
            .iter()
            .filter(|q| q.path.contains("/download"))
            .count(),
        2
    );
    let leftovers: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("subplease-tmp"))
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn dry_run_writes_nothing() {
    let dir = tempdir("dry");
    let cues = dialogue(81, EP);
    fs::write(dir.join("Show S01E01.mkv"), video_with_track(&cues, EP)).unwrap();
    let late = srt(&translated(&cues, 1, 1_500), "x");
    fs::write(dir.join("Show S01E01.id.srt"), &late).unwrap();
    let out = Runner::new("dry").run(&[
        "--dry-run",
        "--offline",
        "--lang",
        "id",
        dir.to_str().unwrap(),
    ]);
    let (stdout, _) = text(&out);
    assert!(
        stdout.contains("[would retime]") && stdout.contains("nothing was written"),
        "{stdout}"
    );
    assert_eq!(read(&dir.join("Show S01E01.id.srt")), late);
    assert!(!dir.join("Show S01E01.id.srt.orig").exists());
}

#[test]
fn unverifiable_existing_subtitle_is_counted_not_hidden() {
    let dir = tempdir("unverifiable");
    fs::write(dir.join("Show S01E01.mkv"), plain_video(EP)).unwrap();
    fs::write(dir.join("Show S01E01.id.srt"), srt(&dialogue(91, EP), "x")).unwrap();
    let out =
        Runner::new("unverifiable").run(&["--offline", "--lang", "id", dir.to_str().unwrap()]);
    let (stdout, _) = text(&out);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        stdout.contains("[not verified]") && stdout.contains("skipped without verification:  1"),
        "{stdout}"
    );
}

#[test]
fn movie_download_with_reference() {
    let dir = tempdir("movie");
    let cues = dialogue(99, 100 * 60_000);
    fs::write(
        dir.join("Inception.2010.1080p.BluRay.x264-GRP.mkv"),
        video_with_track(&cues, 100 * 60_000),
    )
    .unwrap();
    let api = MockApi::start();
    api.route(
        "/movies/search",
        vec![Response::json(r#"{"success":true,"data":[{"movieId":5,"title":"Inception","type":"movie","releaseYear":2010},{"movieId":6,"title":"Inception","type":"movie","releaseYear":1999}]}"#)],
    );
    api.route(
        "/subtitles?movieId=5",
        vec![Response::json(&listing_json(&[(
            60,
            "Inception.2010.1080p.BluRay.x264-GRP",
        )]))],
    );
    let body = srt(&translated(&cues, 3, -2_000), "x");
    api.route(
        "/subtitles/60/download",
        vec![Response::zip(zip(
            &[("Inception.srt", body.as_bytes())],
            true,
        ))],
    );
    let out = Runner::new("movie")
        .api(&api)
        .run(&["--lang", "id", dir.to_str().unwrap()]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("[downloaded]"));
    assert!(
        dir.join("Inception.2010.1080p.BluRay.x264-GRP.id.srt")
            .exists()
    );
}

/// Core behavior needs no external programs: run with an empty PATH.
#[test]
fn works_without_any_external_programs() {
    let dir = tempdir("nopath");
    let cues = dialogue(111, EP);
    fs::write(dir.join("Show S01E01.mkv"), video_with_track(&cues, EP)).unwrap();
    fs::write(
        dir.join("Show S01E01.id.srt"),
        srt(&translated(&cues, 1, 2_000), "x"),
    )
    .unwrap();
    let out = Runner::new("nopath").env("PATH", "").run(&[
        "--offline",
        "--lang",
        "id",
        dir.to_str().unwrap(),
    ]);
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("[retimed]") && stdout.contains("-2.0"),
        "{stdout}"
    );
}
