//! Subtitle documents: parsing, timing extraction and lossless retiming.
//!
//! Retiming rewrites only the timestamp fields of each cue; text, styling,
//! numbering and line endings are preserved byte-for-byte otherwise.

pub mod encoding;
pub mod time;

use encoding::{DecodeError, Encoding};

/// A cue's display interval in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cue {
    pub start: i64,
    pub end: i64,
}

/// Sorted cue intervals used for timing analysis.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timeline {
    cues: Vec<Cue>,
}

/// Cues longer than this are signs, songs or errors, not dialogue.
const MAX_CUE_MS: i64 = 30_000;

impl Timeline {
    /// Build a timeline, dropping inverted, empty, overlong and duplicate cues.
    pub fn new(mut cues: Vec<Cue>) -> Self {
        cues.retain(|c| c.start >= 0 && c.end > c.start && c.end - c.start <= MAX_CUE_MS);
        cues.sort_unstable();
        cues.dedup_by(|b, a| a.start == b.start);
        Self { cues }
    }

    pub fn cues(&self) -> &[Cue] {
        &self.cues
    }

    pub fn len(&self) -> usize {
        self.cues.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    pub fn starts(&self) -> Vec<i64> {
        self.cues.iter().map(|c| c.start).collect()
    }

    pub fn last_end(&self) -> i64 {
        self.cues.iter().map(|c| c.end).max().unwrap_or(0)
    }

    pub fn first_start(&self) -> i64 {
        self.cues.first().map_or(0, |c| c.start)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Srt,
    Ass,
    Vtt,
}

impl Format {
    /// File extension used when writing this format.
    pub fn extension(self, ssa: bool) -> &'static str {
        match self {
            Self::Srt | Self::Vtt => "srt",
            Self::Ass if ssa => "ssa",
            Self::Ass => "ass",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    Decode(DecodeError),
    /// Recognised but unsupported, e.g. MicroDVD or image-based formats.
    UnsupportedFormat(&'static str),
    NotSubtitle,
    NoCues,
    TooLarge,
}

/// Upper bound for a subtitle file accepted for parsing.
pub const MAX_SUBTITLE_BYTES: usize = 8 * 1024 * 1024;

/// A parsed subtitle file.
#[derive(Debug, Clone)]
pub struct Subtitle {
    pub format: Format,
    text: String,
    bom: bool,
    ssa: bool,
    timeline: Timeline,
    /// Number of timestamp lines that could not be parsed.
    pub malformed: usize,
}

fn detect(text: &str) -> Result<Format, ParseError> {
    let head: String = text.chars().take(4096).collect();
    let trimmed = head.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    if trimmed.starts_with("WEBVTT") {
        return Ok(Format::Vtt);
    }
    let lower = head.to_ascii_lowercase();
    if lower.contains("[script info]") || lower.contains("[events]") {
        return Ok(Format::Ass);
    }
    if head.contains("-->") {
        return Ok(Format::Srt);
    }
    if trimmed.starts_with('{') && trimmed.chars().nth(1).is_some_and(|c| c.is_ascii_digit()) {
        return Err(ParseError::UnsupportedFormat("MicroDVD"));
    }
    Err(ParseError::NotSubtitle)
}

/// Split a `start --> end [settings]` line into its parts.
fn split_arrow(line: &str) -> Option<(&str, &str, &str)> {
    let (left, right) = line.split_once("-->")?;
    let right = right.trim_start();
    let end_len = right.find(char::is_whitespace).unwrap_or(right.len());
    Some((left.trim(), &right[..end_len], &right[end_len..]))
}

/// Visit every timestamp line of an SRT/VTT document.
fn arrow_lines(text: &str) -> impl Iterator<Item = (&str, Option<Cue>)> {
    text.split_inclusive('\n').map(|line| {
        let content = line.trim_end_matches(['\r', '\n']);
        let cue = split_arrow(content).and_then(|(a, b, _)| {
            Some(Cue {
                start: time::parse_clock(a)?,
                end: time::parse_clock(b)?,
            })
        });
        (line, cue)
    })
}

struct AssLayout {
    fields: usize,
    start: usize,
    end: usize,
    style: Option<usize>,
    text: usize,
}

fn ass_layout(text: &str) -> Option<AssLayout> {
    let mut in_events = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_events = t.eq_ignore_ascii_case("[events]");
            continue;
        }
        if in_events && let Some(spec) = t.strip_prefix("Format:") {
            let names: Vec<String> = spec
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .collect();
            let find = |n: &str| names.iter().position(|x| x == n);
            return Some(AssLayout {
                fields: names.len(),
                start: find("start")?,
                end: find("end")?,
                style: find("style"),
                text: find("text")?,
            });
        }
    }
    // Missing Format line: use the standard v4+ layout.
    Some(AssLayout {
        fields: 10,
        start: 1,
        end: 2,
        style: Some(3),
        text: 9,
    })
}

/// Styles that conventionally hold on-screen signs and songs, not dialogue.
pub fn is_non_dialogue_style(style: &str) -> bool {
    let s = style.to_ascii_lowercase();
    [
        "sign", "song", "karaoke", "kara", "lyric", "title", "note", "insert", "op", "ed",
        "screen", "logo",
    ]
    .iter()
    .any(|word| {
        s.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|token| token == *word || (word.len() > 3 && token.starts_with(word)))
    })
}

/// Whether an ASS text field is a vector drawing rather than dialogue.
pub fn is_drawing(text: &str) -> bool {
    text.contains("\\p1") || text.contains("\\p2") || text.contains("\\p4")
}

/// Dialogue event fields of an ASS line, if it is one.
fn ass_event<'a>(line: &'a str, layout: &AssLayout) -> Option<Vec<&'a str>> {
    let rest = line.trim_start().strip_prefix("Dialogue:")?;
    let fields: Vec<&str> = rest.splitn(layout.fields, ',').collect();
    (fields.len() == layout.fields).then_some(fields)
}

impl Subtitle {
    pub fn parse(bytes: &[u8], allow_latin_legacy: bool) -> Result<Self, ParseError> {
        if bytes.len() > MAX_SUBTITLE_BYTES {
            return Err(ParseError::TooLarge);
        }
        let decoded = encoding::decode(bytes, allow_latin_legacy).map_err(ParseError::Decode)?;
        let bom = matches!(decoded.encoding, Encoding::Utf8Bom);
        let text = decoded.text.trim_start_matches('\u{feff}').to_owned();
        let format = detect(&text)?;
        let ssa = format == Format::Ass && text.to_ascii_lowercase().contains("[v4 styles]");
        let mut subtitle = Self {
            format,
            text,
            bom,
            ssa,
            timeline: Timeline::default(),
            malformed: 0,
        };
        subtitle.analyse();
        if subtitle.timeline.is_empty() {
            return Err(ParseError::NoCues);
        }
        Ok(subtitle)
    }

    fn analyse(&mut self) {
        let mut cues = Vec::new();
        let mut malformed = 0;
        match self.format {
            Format::Srt | Format::Vtt => {
                for (line, cue) in arrow_lines(&self.text) {
                    match cue {
                        Some(c) => cues.push(c),
                        None if line.contains("-->") => malformed += 1,
                        None => {}
                    }
                }
            }
            Format::Ass => {
                if let Some(layout) = ass_layout(&self.text) {
                    for line in self.text.lines() {
                        let Some(f) = ass_event(line, &layout) else {
                            continue;
                        };
                        let style = layout.style.and_then(|i| f.get(i)).copied().unwrap_or("");
                        let body = f.get(layout.text).copied().unwrap_or("");
                        let times = f
                            .get(layout.start)
                            .and_then(|s| time::parse_ass(s))
                            .zip(f.get(layout.end).and_then(|s| time::parse_ass(s)));
                        match times {
                            Some((start, end))
                                if !is_non_dialogue_style(style) && !is_drawing(body) =>
                            {
                                cues.push(Cue { start, end })
                            }
                            Some(_) => {}
                            None => malformed += 1,
                        }
                    }
                }
            }
        }
        self.timeline = Timeline::new(cues);
        self.malformed = malformed;
    }

    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    /// Extension for writing this subtitle (`srt`, `ass` or `ssa`).
    pub fn extension(&self) -> &'static str {
        self.format.extension(self.ssa)
    }

    /// Apply a cue mapping to every timestamp. The mapping receives the
    /// original `(start, end)` and returns new values; results are clamped
    /// so cues never become negative or inverted.
    pub fn retimed(&self, map: &dyn Fn(Cue) -> Cue) -> Self {
        let fix = |c: Cue| {
            let mapped = map(c);
            let start = mapped.start.max(0);
            let end = mapped.end.max(start + 1);
            Cue { start, end }
        };
        let mut out = String::with_capacity(self.text.len());
        match self.format {
            Format::Srt | Format::Vtt => {
                let sep = if self.format == Format::Srt { ',' } else { '.' };
                for (line, cue) in arrow_lines(&self.text) {
                    let content = line.trim_end_matches(['\r', '\n']);
                    match (cue, split_arrow(content)) {
                        (Some(c), Some((_, _, settings))) => {
                            let c = fix(c);
                            out.push_str(&time::format_clock(c.start, sep));
                            out.push_str(" --> ");
                            out.push_str(&time::format_clock(c.end, sep));
                            out.push_str(settings);
                            out.push_str(&line[content.len()..]);
                        }
                        _ => out.push_str(line),
                    }
                }
            }
            Format::Ass => {
                let layout = ass_layout(&self.text);
                for line in self.text.split_inclusive('\n') {
                    let content = line.trim_end_matches(['\r', '\n']);
                    let rewritten = layout
                        .as_ref()
                        .and_then(|l| retime_ass_line(content, l, &fix));
                    match rewritten {
                        Some(new) => {
                            out.push_str(&new);
                            out.push_str(&line[content.len()..]);
                        }
                        None => out.push_str(line),
                    }
                }
            }
        }
        let mut result = Self {
            text: out,
            ..self.clone()
        };
        result.analyse();
        result
    }

    /// Convert WebVTT to SRT so players that only read `.srt` work.
    /// Other formats are returned unchanged.
    pub fn into_player_format(self) -> Self {
        if self.format != Format::Vtt {
            return self;
        }
        let newline = if self.text.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut out = String::new();
        let mut number = 0;
        let normalized = self.text.replace("\r\n", "\n");
        for block in normalized.split("\n\n") {
            let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
            let Some(timing) = lines.next() else { continue };
            let Some((a, b, _)) = split_arrow(timing) else {
                continue;
            };
            let (Some(start), Some(end)) = (time::parse_clock(a), time::parse_clock(b)) else {
                continue;
            };
            number += 1;
            out.push_str(&format!(
                "{number}{newline}{} --> {}{newline}",
                time::format_clock(start, ','),
                time::format_clock(end, ',')
            ));
            for text in lines {
                out.push_str(text);
                out.push_str(newline);
            }
            out.push_str(newline);
        }
        let mut result = Self {
            format: Format::Srt,
            text: out,
            ..self
        };
        result.analyse();
        result
    }

    /// Encoded bytes, UTF-8 (with the original BOM when there was one).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.text.len() + 3);
        if self.bom {
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        bytes.extend_from_slice(self.text.as_bytes());
        bytes
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

fn retime_ass_line(line: &str, layout: &AssLayout, fix: &dyn Fn(Cue) -> Cue) -> Option<String> {
    let indent = line.len() - line.trim_start().len();
    let rest = line
        .trim_start()
        .strip_prefix("Dialogue:")
        .or_else(|| line.trim_start().strip_prefix("Comment:"))?;
    let kind = &line.trim_start()[..line.trim_start().len() - rest.len()];
    let mut fields: Vec<String> = rest.splitn(layout.fields, ',').map(str::to_owned).collect();
    if fields.len() != layout.fields {
        return None;
    }
    let start_raw = fields.get(layout.start)?;
    let end_raw = fields.get(layout.end)?;
    let cue = Cue {
        start: time::parse_ass(start_raw)?,
        end: time::parse_ass(end_raw)?,
    };
    let lead = |s: &str| s.len() - s.trim_start().len();
    let start_pad = " ".repeat(lead(start_raw));
    let end_pad = " ".repeat(lead(end_raw));
    let new = fix(cue);
    *fields.get_mut(layout.start)? = format!("{start_pad}{}", time::format_ass(new.start));
    *fields.get_mut(layout.end)? = format!("{end_pad}{}", time::format_ass(new.end));
    Some(format!("{}{kind}{}", &line[..indent], fields.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "1\r\n00:00:10,000 --> 00:00:12,500 X1:10\r\nHello 00:00:10,000 --> world\r\n\r\n2\r\n00:00:20,000 --> 00:00:21,000\r\n<i>Bye</i> 42\r\n";

    #[test]
    fn srt_retime_preserves_text_and_endings() {
        let s = Subtitle::parse(SRT.as_bytes(), false).unwrap();
        assert_eq!(s.format, Format::Srt);
        assert_eq!(
            s.timeline().cues(),
            &[
                Cue {
                    start: 10_000,
                    end: 12_500
                },
                Cue {
                    start: 20_000,
                    end: 21_000
                }
            ]
        );
        let r = s.retimed(&|c| Cue {
            start: c.start - 1000,
            end: c.end - 1000,
        });
        assert_eq!(
            r.text(),
            "1\r\n00:00:09,000 --> 00:00:11,500 X1:10\r\nHello 00:00:10,000 --> world\r\n\r\n2\r\n00:00:19,000 --> 00:00:20,000\r\n<i>Bye</i> 42\r\n"
        );
    }

    #[test]
    fn retime_never_produces_negative_or_inverted_cues() {
        let s = Subtitle::parse(SRT.as_bytes(), false).unwrap();
        let r = s.retimed(&|c| Cue {
            start: c.start - 15_000,
            end: c.end - 30_000,
        });
        assert!(r.text().contains("00:00:00,000 --> 00:00:00,001"));
        assert!(r.text().contains("00:00:05,000 --> 00:00:05,001"));
    }

    #[test]
    fn bom_and_lf_round_trip() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(b"1\n00:00:01.000 --> 00:00:02.000\nhi\n");
        let s = Subtitle::parse(&bytes, false).unwrap();
        assert_eq!(
            s.retimed(&|c| c).to_bytes(),
            b"\xEF\xBB\xBF1\n00:00:01,000 --> 00:00:02,000\nhi\n"
        );
    }

    #[test]
    fn ass_filters_signs_and_retimes_fields_only() {
        let ass = "[Script Info]\nTitle: x\n\n[V4+ Styles]\nFormat: Name\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,Hi, there, 0:00:01.00\nDialogue: 0,0:00:03.00,0:00:04.00,Signs,,0,0,0,,{\\pos(1,1)}SIGN\nDialogue: 0,0:00:05.00,0:00:06.00,Default,,0,0,0,,{\\p1}m 0 0 l 1 1\nComment: 0,0:00:07.00,0:00:08.00,Default,,0,0,0,,note\n";
        let s = Subtitle::parse(ass.as_bytes(), false).unwrap();
        assert_eq!(s.format, Format::Ass);
        assert_eq!(s.extension(), "ass");
        assert_eq!(
            s.timeline().cues(),
            &[Cue {
                start: 1000,
                end: 2500
            }]
        );
        let r = s.retimed(&|c| Cue {
            start: c.start + 1000,
            end: c.end + 1000,
        });
        assert!(
            r.text().contains(
                "Dialogue: 0,0:00:02.00,0:00:03.50,Default,,0,0,0,,Hi, there, 0:00:01.00\n"
            )
        );
        assert!(r.text().contains("Comment: 0,0:00:08.00,0:00:09.00"));
    }

    #[test]
    fn vtt_converts_to_srt() {
        let vtt = "WEBVTT\n\nNOTE hi\n\n1\n00:01.000 --> 00:02.000 align:start\nOne\n\n00:00:03.500 --> 00:00:04.000\nTwo\n";
        let s = Subtitle::parse(vtt.as_bytes(), false)
            .unwrap()
            .into_player_format();
        assert_eq!(s.format, Format::Srt);
        assert_eq!(
            s.text(),
            "1\n00:00:01,000 --> 00:00:02,000\nOne\n\n2\n00:00:03,500 --> 00:00:04,000\nTwo\n\n"
        );
    }

    #[test]
    fn rejects_non_subtitles() {
        assert_eq!(
            Subtitle::parse(b"hello world", false).unwrap_err(),
            ParseError::NotSubtitle
        );
        assert_eq!(
            Subtitle::parse(b"{1}{25}Hello", false).unwrap_err(),
            ParseError::UnsupportedFormat("MicroDVD")
        );
        assert_eq!(
            Subtitle::parse(b"1\n00:00:05,000 --> 00:00:01,000\nx\n", false).unwrap_err(),
            ParseError::NoCues
        );
        let s = Subtitle::parse(
            b"1\n00:00:01,000 --> 00:00:02,000\nx\n\n2\n00:0x:01,000 --> 00:00:02,000\ny\n",
            false,
        )
        .unwrap();
        assert_eq!(s.malformed, 1);
    }

    #[test]
    fn non_dialogue_styles() {
        for s in [
            "Signs",
            "OP Romaji",
            "ED-Kara",
            "Song_Lyrics",
            "TitleCard",
            "sign 2",
        ] {
            assert!(is_non_dialogue_style(s), "{s}");
        }
        for s in [
            "Default",
            "Main",
            "Italics",
            "Flashback",
            "Opinion",
            "Edward",
        ] {
            assert!(!is_non_dialogue_style(s), "{s}");
        }
    }
}
