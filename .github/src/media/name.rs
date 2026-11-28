//! Release-name parsing for videos, folders and subtitle archive entries.

use std::collections::BTreeSet;
use std::fmt;

/// Season and episode numbers. `season` is `None` for absolute numbering
/// (common for anime: `Title - 07`). Several episodes mean a multi-episode
/// file such as `S11E17E18`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EpisodeId {
    pub season: Option<u32>,
    pub episodes: Vec<u32>,
}

impl EpisodeId {
    pub fn single(season: Option<u32>, episode: u32) -> Self {
        Self {
            season,
            episodes: vec![episode],
        }
    }

    /// Whether a subtitle labelled `other` can belong to this video. An
    /// absent season on either side matches any season.
    pub fn accepts(&self, other: &EpisodeId) -> bool {
        let season_ok = match (self.season, other.season) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        season_ok && self.episodes == other.episodes
    }
}

impl fmt::Display for EpisodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(s) = self.season {
            write!(f, "S{s:02}")?;
        }
        for e in &self.episodes {
            write!(f, "E{e:02}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Episode(EpisodeId),
    /// A whole season (`S01`, `Season 1`, `Complete`).
    SeasonPack(Option<u32>),
    /// A special with a fractional number (`Title - 12.5`): an episode
    /// that must not be confused with episode 12.
    Special,
    Movie,
}

/// Release attributes used to rank subtitle candidates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseTags {
    pub group: Option<String>,
    pub resolution: Option<String>,
    pub source: Option<String>,
    pub tokens: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedName {
    /// Primary title first, then aliases. May be empty.
    pub titles: Vec<String>,
    pub year: Option<u16>,
    pub kind: Kind,
    pub version: Option<u32>,
    pub release: ReleaseTags,
}

const RESOLUTIONS: &[&str] = &["480p", "576p", "720p", "1080p", "1080i", "2160p", "4k"];
const SOURCES: &[(&str, &str)] = &[
    ("bluray", "bluray"),
    ("blu-ray", "bluray"),
    ("bdrip", "bluray"),
    ("brrip", "bluray"),
    ("bd", "bluray"),
    ("remux", "bluray"),
    ("web-dl", "web"),
    ("webdl", "web"),
    ("webrip", "web"),
    ("web", "web"),
    ("hdtv", "hdtv"),
    ("dvdrip", "dvd"),
    ("dvd", "dvd"),
];
/// Words that end a title when no episode marker is present.
const STOP_WORDS: &[&str] = &[
    "x264",
    "x265",
    "h264",
    "h265",
    "hevc",
    "avc",
    "10bit",
    "8bit",
    "aac",
    "ac3",
    "dts",
    "ddp5",
    "dd5",
    "proper",
    "repack",
    "extended",
    "unrated",
    "remastered",
    "internal",
    "multi",
    "dual",
    "subbed",
    "dubbed",
    "nf",
    "amzn",
    "dsnp",
    "hmax",
    "atvp",
    "cr",
    "hulu",
];

fn is_tag(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    RESOLUTIONS.contains(&w.as_str())
        || SOURCES.iter().any(|(k, _)| *k == w)
        || STOP_WORDS.contains(&w.as_str())
        || is_hash(&w)
}

fn is_hash(word: &str) -> bool {
    word.len() == 8
        && word.bytes().all(|b| b.is_ascii_hexdigit())
        && word.bytes().any(|b| b.is_ascii_digit())
}

fn year_of(word: &str) -> Option<u16> {
    let w = word.trim_matches(|c: char| c == '(' || c == ')');
    let y: u16 = (w.len() == 4).then(|| w.parse().ok()).flatten()?;
    (1900..=2099).contains(&y).then_some(y)
}

/// Byte scanner over the lowercase name. Byte offsets are shared with the
/// original string because ASCII lowercasing preserves lengths.
struct Scan<'a> {
    b: &'a [u8],
}

impl Scan<'_> {
    fn at(&self, i: usize) -> Option<u8> {
        self.b.get(i).copied()
    }

    fn boundary_before(&self, i: usize) -> bool {
        i == 0 || !self.at(i - 1).is_some_and(|c| c.is_ascii_alphanumeric())
    }

    fn boundary_after(&self, i: usize) -> bool {
        !self.at(i).is_some_and(|c| c.is_ascii_alphanumeric())
    }

    /// Read 1..=max digits at `i`; returns (value, next index).
    fn digits(&self, i: usize, max: usize) -> Option<(u32, usize)> {
        let mut j = i;
        let mut value: u32 = 0;
        while j - i < max
            && let Some(c) = self.at(j).filter(u8::is_ascii_digit)
        {
            value = value * 10 + u32::from(c - b'0');
            j += 1;
        }
        (j > i).then_some((value, j))
    }

    /// Optional `v2` revision suffix.
    fn version(&self, i: usize) -> (Option<u32>, usize) {
        if self.at(i) == Some(b'v')
            && let Some((v, j)) = self.digits(i + 1, 1)
        {
            return (Some(v), j);
        }
        (None, i)
    }
}

struct Marker {
    start: usize,
    end: usize,
    kind: Kind,
    version: Option<u32>,
}

/// `S01E02`, `S01E02E03`, `S01E02-E03`, `S01E02-03`, `S01.E02`, `S1E2v2`.
fn sxxexx(s: &Scan, i: usize) -> Option<Marker> {
    if s.at(i) != Some(b's') || !s.boundary_before(i) {
        return None;
    }
    let (season, mut j) = s.digits(i + 1, 2)?;
    if matches!(s.at(j), Some(b'.' | b' ' | b'_'))
        && s.at(j + 1) == Some(b'e')
        && s.at(j + 2).is_some_and(|c| c.is_ascii_digit())
    {
        j += 1;
    }
    if s.at(j) != Some(b'e') {
        // A bare season token, e.g. a season pack folder.
        return s.boundary_after(j).then_some(Marker {
            start: i,
            end: j,
            kind: Kind::SeasonPack(Some(season)),
            version: None,
        });
    }
    let (first, mut j) = s.digits(j + 1, 4)?;
    let mut episodes = vec![first];
    loop {
        let k = match (s.at(j), s.at(j + 1)) {
            (Some(b'e'), _) => j + 1,
            (Some(b'-'), Some(b'e')) => j + 2,
            (Some(b'-'), Some(c)) if c.is_ascii_digit() => j + 1,
            _ => break,
        };
        match s.digits(k, 4) {
            Some((n, next)) if n > *episodes.last()? && n - *episodes.last()? <= 3 => {
                episodes.extend(*episodes.last()? + 1..=n);
                j = next;
            }
            _ => break,
        }
    }
    let (version, j) = s.version(j);
    s.boundary_after(j).then_some(Marker {
        start: i,
        end: j,
        kind: Kind::Episode(EpisodeId {
            season: Some(season),
            episodes,
        }),
        version,
    })
}

/// `1x07`.
fn nxnn(s: &Scan, i: usize) -> Option<Marker> {
    if !s.boundary_before(i) {
        return None;
    }
    let (season, j) = s.digits(i, 2)?;
    if s.at(j) != Some(b'x') {
        return None;
    }
    let (episode, k) = s.digits(j + 1, 3)?;
    if k - (j + 1) < 2 || !s.boundary_after(k) {
        return None;
    }
    Some(Marker {
        start: i,
        end: k,
        kind: Kind::Episode(EpisodeId::single(Some(season), episode)),
        version: None,
    })
}

fn word_at(s: &Scan, i: usize, word: &str) -> bool {
    s.boundary_before(i)
        && s.b
            .get(i..i + word.len())
            .is_some_and(|w| w == word.as_bytes())
        && s.boundary_after(i + word.len())
}

fn skip_spaces(s: &Scan, mut i: usize) -> usize {
    while matches!(s.at(i), Some(b' ' | b'.' | b'_' | b'-')) {
        i += 1;
    }
    i
}

/// `Season 1 Episode 7`, `Season 1`, `Episode 7`, `Ep 7`, `E07`.
fn worded(s: &Scan, i: usize) -> Option<Marker> {
    if word_at(s, i, "season") {
        let (season, j) = s.digits(skip_spaces(s, i + 6), 2)?;
        let k = skip_spaces(s, j);
        for w in ["episode", "ep"] {
            if word_at(s, k, w)
                && let Some((ep, end)) = s.digits(skip_spaces(s, k + w.len()), 4)
            {
                return Some(Marker {
                    start: i,
                    end,
                    kind: Kind::Episode(EpisodeId::single(Some(season), ep)),
                    version: None,
                });
            }
        }
        return s.boundary_after(j).then_some(Marker {
            start: i,
            end: j,
            kind: Kind::SeasonPack(Some(season)),
            version: None,
        });
    }
    for w in ["episode", "ep"] {
        if word_at(s, i, w) {
            let (ep, j) = s.digits(skip_spaces(s, i + w.len()), 4)?;
            let (version, j) = s.version(j);
            return s.boundary_after(j).then_some(Marker {
                start: i,
                end: j,
                kind: Kind::Episode(EpisodeId::single(None, ep)),
                version,
            });
        }
    }
    if s.at(i) == Some(b'e') && s.boundary_before(i) {
        let (ep, j) = s.digits(i + 1, 4)?;
        let (version, j) = s.version(j);
        if j - i >= 3 && s.boundary_after(j) {
            return Some(Marker {
                start: i,
                end: j,
                kind: Kind::Episode(EpisodeId::single(None, ep)),
                version,
            });
        }
    }
    if word_at(s, i, "complete") {
        return Some(Marker {
            start: i,
            end: i + 8,
            kind: Kind::SeasonPack(None),
            version: None,
        });
    }
    None
}

/// Anime absolute numbering: `Title - 07`, `Title - 07v2`, `Title - 1071`.
fn dash_number(s: &Scan, i: usize) -> Option<Marker> {
    if s.b.get(i..i + 3) != Some(b" - ") {
        return None;
    }
    let (ep, j) = s.digits(i + 3, 4)?;
    if j - (i + 3) == 4 && year_of(std::str::from_utf8(s.b.get(i + 3..j)?).ok()?).is_some() {
        return None;
    }
    let (version, j) = s.version(j);
    s.boundary_after(j).then_some(Marker {
        start: i,
        end: j,
        kind: Kind::Episode(EpisodeId::single(None, ep)),
        version,
    })
}

fn find_marker(lower: &str) -> Option<Marker> {
    let s = Scan {
        b: lower.as_bytes(),
    };
    // Prefer explicit season/episode markers anywhere over weaker forms.
    let strong =
        (0..lower.len()).find_map(|i| sxxexx(&s, i).filter(|m| matches!(m.kind, Kind::Episode(_))));
    strong
        .or_else(|| (0..lower.len()).find_map(|i| nxnn(&s, i)))
        .or_else(|| {
            (0..lower.len())
                .find_map(|i| worded(&s, i).filter(|m| matches!(m.kind, Kind::Episode(_))))
        })
        .or_else(|| (0..lower.len()).find_map(|i| dash_number(&s, i)))
        .or_else(|| (0..lower.len()).find_map(|i| sxxexx(&s, i).or_else(|| worded(&s, i))))
}

/// Remove `[...]` groups, returning the remaining text and the contents.
fn strip_brackets(stem: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(stem.len());
    let mut groups = Vec::new();
    let mut rest = stem;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find(']') {
            Some(close) => {
                groups.push(after[..close].trim().to_owned());
                out.push(' ');
                rest = &after[close + 1..];
            }
            None => {
                rest = after;
            }
        }
    }
    out.push_str(rest);
    (out, groups)
}

fn normalize_separators(s: &str) -> String {
    // Dots and underscores separate words in scene names; keep dots that
    // sit between digits only when they are not an S01.E02-style marker.
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        out.push(if c == '.' || c == '_' { ' ' } else { c });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Split `Title (Alias)` and `Title aka Alias` into separate titles and
/// pull out a trailing year.
fn split_title(raw: &str, strip_trailing_year: bool) -> (Vec<String>, Option<u16>) {
    let mut year = None;
    let mut titles = Vec::new();
    let mut main = String::new();
    let mut rest = raw;
    while let Some(open) = rest.find('(') {
        main.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find(')') else {
            rest = after;
            continue;
        };
        let inner = after[..close].trim();
        match year_of(inner) {
            Some(y) => year = Some(y),
            None if !inner.is_empty() && !inner.split_whitespace().all(is_tag) => {
                titles.push(inner.to_owned())
            }
            None => {}
        }
        rest = &after[close + 1..];
    }
    main.push_str(rest);
    let mut words: Vec<&str> = main.split_whitespace().collect();
    // A trailing bare year belongs to the release, unless it is the only word
    // (titles such as "1917").
    if strip_trailing_year
        && words.len() > 1
        && let Some(y) = words.last().and_then(|w| year_of(w))
    {
        year = year.or(Some(y));
        words.pop();
    }
    let main = words.join(" ");
    let parts: Vec<String> = main
        .split(" aka ")
        .chain(main.split(" AKA ").skip(1))
        .map(|p| {
            p.trim_matches(|c: char| c == '-' || c == ' ' || c == ',')
                .to_owned()
        })
        .filter(|p| !p.is_empty())
        .collect();
    let mut seen = BTreeSet::new();
    let ordered: Vec<String> = parts
        .into_iter()
        .chain(titles)
        .filter(|t| seen.insert(t.to_ascii_lowercase()))
        .collect();
    (ordered, year)
}

fn release_tags(
    lowered_words: &[String],
    leading_group: Option<String>,
    trailing_group: Option<String>,
) -> ReleaseTags {
    let mut tags = ReleaseTags {
        group: leading_group.or(trailing_group),
        ..ReleaseTags::default()
    };
    for w in lowered_words {
        if tags.resolution.is_none() && RESOLUTIONS.contains(&w.as_str()) {
            tags.resolution = Some(w.clone());
        }
        if tags.source.is_none()
            && let Some((_, s)) = SOURCES.iter().find(|(k, _)| k == w)
        {
            tags.source = Some((*s).to_owned());
        }
        tags.tokens.insert(w.clone());
    }
    if let Some(g) = &tags.group {
        tags.tokens.insert(g.to_ascii_lowercase());
    }
    tags
}

/// Trailing `-GROUP` of a scene name, if present.
fn trailing_group(stem: &str) -> Option<String> {
    let (_, tail) = stem.rsplit_once('-')?;
    let tail = tail.trim();
    let ok = (2..=20).contains(&tail.len())
        && tail.chars().all(|c| c.is_ascii_alphanumeric())
        && !tail.chars().all(|c| c.is_ascii_digit())
        && !is_tag(tail)
        && !tail.contains(' ');
    ok.then(|| tail.to_owned())
}

/// `Show S2 - 07` and `Show Season 2 - 07`: a season token right before an
/// absolute episode number belongs to the episode, not the title.
fn carry_season(title: &str, kind: Kind) -> (&str, Kind) {
    let Kind::Episode(EpisodeId {
        season: None,
        episodes,
    }) = &kind
    else {
        return (title, kind);
    };
    let trimmed = title.trim_end_matches([' ', '-']);
    let lower = trimmed.to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let (season, cut_words) = match words.as_slice() {
        [.., "season", n] => (n.parse::<u32>().ok(), 2),
        [.., w] if w.len() <= 3 && w.starts_with('s') => {
            (w.get(1..).and_then(|n| n.parse().ok()), 1)
        }
        _ => (None, 0),
    };
    let Some(season) = season.filter(|_| words.len() > cut_words) else {
        return (title, kind);
    };
    let keep: usize = trimmed
        .split_whitespace()
        .take(words.len() - cut_words)
        .map(|w| w.len() + 1)
        .sum();
    let head = trimmed.get(..keep.min(trimmed.len())).unwrap_or(trimmed);
    (
        head,
        Kind::Episode(EpisodeId {
            season: Some(season),
            episodes: episodes.clone(),
        }),
    )
}

/// `Title - 12.5`: a decimal episode number marks a special.
fn is_fractional_special(text: &str) -> bool {
    let b = text.as_bytes();
    text.match_indices(" - ").any(|(i, _)| {
        let mut j = i + 3;
        while b.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
        }
        j > i + 3 && b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(u8::is_ascii_digit)
    })
}

/// Parse a file or folder name without its extension.
pub fn parse(stem: &str) -> ParsedName {
    let (without_brackets, groups) = strip_brackets(stem);
    let leading_group = stem
        .trim_start()
        .starts_with('[')
        .then(|| groups.first().cloned())
        .flatten()
        .filter(|g| !g.split_whitespace().all(is_tag) && !g.is_empty());
    let text = normalize_separators(&without_brackets);
    let lower = text.to_ascii_lowercase();
    let marker = find_marker(&lower);

    let (title_part, tail_part, kind, version) = match marker {
        Some(m) => (
            text.get(..m.start).unwrap_or(""),
            text.get(m.end..).unwrap_or(""),
            m.kind,
            m.version,
        ),
        None => {
            // Movie: the title ends at the last year before the first tag
            // ("Blade Runner 2049 2017 1080p"), or at the first tag.
            let words: Vec<&str> = text.split_whitespace().collect();
            let first_tag = words
                .iter()
                .skip(1)
                .position(|w| is_tag(w))
                .map_or(words.len(), |i| i + 1);
            let cut = words
                .iter()
                .take(first_tag)
                .enumerate()
                .skip(1)
                .filter(|(_, w)| year_of(w).is_some())
                .map(|(i, _)| i)
                .next_back()
                .unwrap_or(first_tag);
            let end_byte = words
                .iter()
                .take(cut)
                .map(|w| w.len() + 1)
                .sum::<usize>()
                .min(text.len());
            let (head, tail) = text.split_at(end_byte);
            (head, tail, Kind::Movie, None)
        }
    };
    let (title_part, kind) = carry_season(title_part, kind);
    let kind = if is_fractional_special(&without_brackets) {
        Kind::Special
    } else {
        kind
    };
    let is_movie = kind == Kind::Movie;
    let (mut titles, mut year) =
        split_title(title_part.trim().trim_end_matches(['-', ' ']), !is_movie);
    let tail_words: Vec<String> = tail_part
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .chain(groups.iter().flat_map(|g| g.split_whitespace()))
        .map(|w| {
            w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .to_ascii_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect();
    if year.is_none() {
        year = tail_words.iter().find_map(|w| year_of(w));
    }
    if is_movie && titles.is_empty() {
        titles = split_title(&text, false).0;
    }
    let release = release_tags(&tail_words, leading_group, trailing_group(stem));
    ParsedName {
        titles,
        year,
        kind,
        version,
        release,
    }
}

/// Episode identity of a subtitle archive entry. Besides the forms that
/// [`parse`] understands, accepts a bare leading number (`07.srt`,
/// `07 - Title.srt`) because packs often use it.
pub fn entry_identity(file_name: &str) -> Option<EpisodeId> {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let stem = base.rsplit_once('.').map_or(base, |(s, _)| s);
    if let Kind::Episode(id) = parse(stem).kind {
        return Some(id);
    }
    let digits: String = stem
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let rest = stem.trim_start().get(digits.len()..).unwrap_or("");
    let boundary = rest.chars().next().is_none_or(|c| !c.is_alphanumeric());
    if (1..=3).contains(&digits.len()) && boundary {
        return digits.parse().ok().map(|e| EpisodeId::single(None, e));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(name: &str) -> (Vec<String>, Option<EpisodeId>) {
        let p = parse(name);
        let id = match p.kind {
            Kind::Episode(id) => Some(id),
            _ => None,
        };
        (p.titles, id)
    }

    #[test]
    fn witch_hat_atelier_judas_all_episodes() {
        for ep in 1..=13u32 {
            let suffix = if ep == 7 { "v2" } else { "" };
            let name = format!("[Judas] Witch Hat Atelier - S01E{ep:02}{suffix}");
            let p = parse(&name);
            assert_eq!(p.titles, ["Witch Hat Atelier"], "{name}");
            assert_eq!(
                p.kind,
                Kind::Episode(EpisodeId::single(Some(1), ep)),
                "{name}"
            );
            assert_eq!(p.release.group.as_deref(), Some("Judas"));
            assert_eq!(p.version, (ep == 7).then_some(2));
        }
        let p = parse(
            "[Judas] Tongari Boushi no Atelier (Witch Hat Atelier) - S01E03 [1080p][HEVC x265 10bit][Multi-Subs]",
        );
        assert_eq!(p.titles, ["Tongari Boushi no Atelier", "Witch Hat Atelier"]);
        assert_eq!(p.release.resolution.as_deref(), Some("1080p"));
        let folder =
            parse("[Judas] Witch Hat Atelier (Season 1) [1080p][HEVC x265 10bit][Multi-Subs]");
        assert_eq!(folder.titles, ["Witch Hat Atelier"]);
    }

    #[test]
    fn modern_family_names() {
        let p = parse("Modern.Family.S01E02.720p.BluRay.x264-DEMAND");
        assert_eq!(p.titles, ["Modern Family"]);
        assert_eq!(p.kind, Kind::Episode(EpisodeId::single(Some(1), 2)));
        assert_eq!(p.release.group.as_deref(), Some("DEMAND"));
        assert_eq!(p.release.source.as_deref(), Some("bluray"));
        assert_eq!(
            episode("Modern Family - S11E17E18").1,
            Some(EpisodeId {
                season: Some(11),
                episodes: vec![17, 18]
            })
        );
        assert_eq!(
            episode("Modern Family S11E17-E18").1.map(|i| i.episodes),
            Some(vec![17, 18])
        );
        assert_eq!(
            episode("Modern Family S11E17-18").1.map(|i| i.episodes),
            Some(vec![17, 18])
        );
        assert_eq!(
            parse("Modern.Family.S01.720p.BluRay").kind,
            Kind::SeasonPack(Some(1))
        );
        assert_eq!(
            parse("Modern Family Season 1 Complete").kind,
            Kind::SeasonPack(Some(1))
        );
    }

    #[test]
    fn other_episode_forms() {
        assert_eq!(
            episode("[SubsPlease] Spy x Family S2 - 07 (1080p)"),
            (
                vec!["Spy x Family".into()],
                Some(EpisodeId::single(Some(2), 7))
            )
        );
        assert_eq!(
            episode("Show Season 3 - 04").1,
            Some(EpisodeId::single(Some(3), 4))
        );
        assert_eq!(parse("[Group] Show - 12.5 [1080p]").kind, Kind::Special);
        assert_eq!(
            parse("[Group] Show - 12 [1080p]").kind,
            Kind::Episode(EpisodeId::single(None, 12))
        );
        assert_eq!(episode("Show Us - 03").0, ["Show Us"]);
        assert_eq!(
            episode("The Office 2x05 The Fight").1,
            Some(EpisodeId::single(Some(2), 5))
        );
        assert_eq!(
            episode("Show Season 11 Episode 17").1,
            Some(EpisodeId::single(Some(11), 17))
        );
        assert_eq!(
            episode("[SubsPlease] Frieren - 07 (1080p) [ABCD1234]"),
            (vec!["Frieren".into()], Some(EpisodeId::single(None, 7)))
        );
        assert_eq!(
            episode("One Piece - 1071v2").1,
            Some(EpisodeId::single(None, 1071))
        );
        assert_eq!(episode("Mob Psycho 100 - 03").0, ["Mob Psycho 100"]);
        assert_eq!(episode("Doctor Who (2005) S01E01").0, ["Doctor Who"]);
        assert_eq!(parse("Doctor Who (2005) S01E01").year, Some(2005));
        assert_eq!(
            episode("show.s01.e02.hdtv").1,
            Some(EpisodeId::single(Some(1), 2))
        );
        // Not markers.
        assert_eq!(episode("Seven Samurai 1954").1, None);
        assert_eq!(episode("Blade Runner 2049 2017 1080p").1, None);
    }

    #[test]
    fn movies() {
        let p = parse("Inception.2010.1080p.BluRay.x264-GROUP");
        assert_eq!(
            (p.titles.clone(), p.year, p.kind),
            (vec!["Inception".into()], Some(2010), Kind::Movie)
        );
        let p = parse("1917 (2019) [2160p]");
        assert_eq!(
            (p.titles.clone(), p.year),
            (vec!["1917".into()], Some(2019))
        );
        let p = parse("Blade Runner 2049 2017 1080p");
        assert_eq!(
            (p.titles.clone(), p.year),
            (vec!["Blade Runner 2049".into()], Some(2017))
        );
        let p = parse("Seven Samurai 1954");
        assert_eq!(
            (p.titles.clone(), p.year),
            (vec!["Seven Samurai".into()], Some(1954))
        );
        let p = parse("Spirited Away aka Sen to Chihiro (2001)");
        assert_eq!(p.titles, ["Spirited Away", "Sen to Chihiro"]);
        let p = parse("Amélie (2001)");
        assert_eq!(p.titles, ["Amélie"]);
    }

    #[test]
    fn archive_entries() {
        assert_eq!(
            entry_identity("Modern.Family.S01E02.720p.srt"),
            Some(EpisodeId::single(Some(1), 2))
        );
        assert_eq!(
            entry_identity("pack/Season 1/07.srt"),
            Some(EpisodeId::single(None, 7))
        );
        assert_eq!(
            entry_identity("07 - The Witch.ass"),
            Some(EpisodeId::single(None, 7))
        );
        assert_eq!(
            entry_identity("Witch Hat Atelier - 07.srt"),
            Some(EpisodeId::single(None, 7))
        );
        assert_eq!(entry_identity("E12.srt"), Some(EpisodeId::single(None, 12)));
        assert_eq!(entry_identity("readme.srt"), None);
        assert_eq!(entry_identity("2160p.srt"), None);
    }

    #[test]
    fn identity_acceptance() {
        let v = EpisodeId::single(Some(1), 2);
        assert!(v.accepts(&EpisodeId::single(Some(1), 2)));
        assert!(v.accepts(&EpisodeId::single(None, 2)));
        assert!(!v.accepts(&EpisodeId::single(Some(2), 2)));
        assert!(!v.accepts(&EpisodeId::single(Some(1), 3)));
        let double = EpisodeId {
            season: Some(11),
            episodes: vec![17, 18],
        };
        assert!(!double.accepts(&EpisodeId::single(Some(11), 17)));
        assert_eq!(double.to_string(), "S11E17E18");
    }
}
