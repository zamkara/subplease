//! Minimal Matroska/WebM reader: duration and subtitle track timing.
//!
//! The reader walks EBML element headers and seeks over everything it does
//! not need (video and audio frames), so even multi-gigabyte files are read
//! with a few megabytes of I/O. Supported subtitle codecs: text (`S_TEXT/*`,
//! ASS/SSA, WebVTT), PGS (`S_HDMV/PGS`) and VobSub (`S_VOBSUB`); for image
//! codecs only timing is used.

use crate::subtitle::{self, Cue, Timeline};
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
use std::io::{self, Read, Seek, SeekFrom};

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
const DURATION: u32 = 0x4489;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const LANGUAGE: u32 = 0x22_B59C;
const LANGUAGE_BCP47: u32 = 0x22_B59D;
const NAME: u32 = 0x536E;
const FLAG_FORCED: u32 = 0x55AA;
const CONTENT_ENCODINGS: u32 = 0x6D80;
const CONTENT_ENCODING: u32 = 0x6240;
const CONTENT_COMPRESSION: u32 = 0x5034;
const CONTENT_COMP_ALGO: u32 = 0x4254;
const CONTENT_COMP_SETTINGS: u32 = 0x4255;
const CLUSTER: u32 = 0x1F43_B675;
const CLUSTER_TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const BLOCK_DURATION: u32 = 0x9B;
/// Level-1 elements that end an unknown-size cluster.
const LEVEL1: &[u32] = &[
    CLUSTER,
    0x114D_9B74,
    INFO,
    TRACKS,
    0x1C53_BB6B,
    0x1043_A770,
    0x1254_C367,
    0x1941_A469,
];

const SUBTITLE_TRACK_TYPE: u64 = 0x11;
const MAX_ELEMENT_READ: u64 = 4 * 1024 * 1024;
const MAX_BLOCK_READ: u64 = 512 * 1024;
const MAX_CUES: usize = 50_000;
/// Duration assumed for text cues without an explicit duration.
const DEFAULT_TEXT_CUE_MS: i64 = 4_000;
/// Largest plausible block timestamp (one week).
const MAX_TIMESTAMP_MS: i64 = 7 * 24 * 3_600_000;

#[derive(Debug)]
pub enum MkvError {
    Io(io::Error),
    NotMatroska,
    Malformed(&'static str),
}

impl From<io::Error> for MkvError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Self::Malformed("truncated file")
        } else {
            Self::Io(e)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleCodec {
    Text,
    Ass,
    WebVtt,
    Pgs,
    VobSub,
    Other,
}

impl SubtitleCodec {
    fn from_id(id: &str) -> Self {
        match id {
            "S_TEXT/UTF8" | "S_TEXT/ASCII" => Self::Text,
            "S_TEXT/ASS" | "S_TEXT/SSA" | "S_ASS" | "S_SSA" => Self::Ass,
            "S_TEXT/WEBVTT" | "D_WEBVTT/SUBTITLES" => Self::WebVtt,
            "S_HDMV/PGS" => Self::Pgs,
            "S_VOBSUB" => Self::VobSub,
            _ => Self::Other,
        }
    }

    pub fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::Ass | Self::WebVtt)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Compression {
    None,
    Zlib,
    HeaderStrip(Vec<u8>),
    Unsupported,
}

/// An embedded subtitle track and its dialogue timing.
#[derive(Debug, Clone)]
pub struct SubtitleTrack {
    pub number: u64,
    pub codec: SubtitleCodec,
    pub codec_id: String,
    pub language: Option<String>,
    pub name: Option<String>,
    pub forced: bool,
    pub timeline: Timeline,
}

impl SubtitleTrack {
    /// Tracks named like "Signs & Songs" or flagged forced only cover
    /// on-screen text and make poor timing references.
    pub fn is_signs_only(&self) -> bool {
        self.forced
            || self.name.as_deref().is_some_and(|n| {
                let n = n.to_ascii_lowercase();
                n.contains("sign") || n.contains("song") || n.contains("forced")
            })
    }
}

#[derive(Debug, Clone, Default)]
pub struct MkvInfo {
    pub duration_ms: Option<i64>,
    pub subtitle_tracks: Vec<SubtitleTrack>,
}

struct TrackState {
    track: SubtitleTrack,
    compression: Compression,
    cues: Vec<Cue>,
    /// PGS: start of the currently shown composition.
    open_since: Option<i64>,
}

struct Reader<R> {
    inner: R,
}

impl<R: Read + Seek> Reader<R> {
    fn pos(&mut self) -> io::Result<u64> {
        self.inner.stream_position()
    }

    fn byte(&mut self) -> io::Result<u8> {
        let mut b = [0u8; 1];
        self.inner.read_exact(&mut b)?;
        Ok(b[0])
    }

    /// Element ID with its marker bits, 1–4 bytes.
    fn id(&mut self) -> Result<u32, MkvError> {
        let first = self.byte()?;
        let len = first.leading_zeros() as usize + 1;
        if len > 4 {
            return Err(MkvError::Malformed("bad element id"));
        }
        let mut id = u32::from(first);
        for _ in 1..len {
            id = (id << 8) | u32::from(self.byte()?);
        }
        Ok(id)
    }

    /// Element size; `None` means unknown size.
    fn size(&mut self) -> Result<Option<u64>, MkvError> {
        let first = self.byte()?;
        let len = first.leading_zeros() as usize + 1;
        if len > 8 {
            return Err(MkvError::Malformed("bad element size"));
        }
        let mask = if len == 8 { 0 } else { 0xFFu8 >> len };
        let mut value = u64::from(first & mask);
        let mut all_ones = (first & mask) == mask;
        for _ in 1..len {
            let b = self.byte()?;
            all_ones &= b == 0xFF;
            value = (value << 8) | u64::from(b);
        }
        Ok((!all_ones).then_some(value))
    }

    fn header(&mut self) -> Result<(u32, Option<u64>), MkvError> {
        Ok((self.id()?, self.size()?))
    }

    fn bytes(&mut self, size: u64, limit: u64) -> Result<Vec<u8>, MkvError> {
        if size > limit {
            return Err(MkvError::Malformed("element too large"));
        }
        let mut buf = vec![0u8; usize::try_from(size).map_err(|_| MkvError::Malformed("size"))?];
        self.inner.read_exact(&mut buf)?;
        Ok(buf)
    }

    fn skip(&mut self, size: u64) -> Result<(), MkvError> {
        let offset = i64::try_from(size).map_err(|_| MkvError::Malformed("size"))?;
        self.inner.seek(SeekFrom::Current(offset))?;
        Ok(())
    }
}

fn uint(b: &[u8]) -> u64 {
    b.iter()
        .take(8)
        .fold(0, |acc, &x| (acc << 8) | u64::from(x))
}

fn float(b: &[u8]) -> Option<f64> {
    match b.len() {
        4 => Some(f64::from(f32::from_be_bytes(b.try_into().ok()?))),
        8 => Some(f64::from_be_bytes(b.try_into().ok()?)),
        _ => None,
    }
}

/// Iterate children of an in-memory master element.
fn children(mut data: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let mut r = Reader {
            inner: io::Cursor::new(data),
        };
        let (id, size) = r.header().ok()?;
        let start = usize::try_from(r.inner.position()).ok()?;
        let len = usize::try_from(size?).ok()?;
        let body = data.get(start..start.checked_add(len)?)?;
        data = data.get(start + len..).unwrap_or(&[]);
        Some((id, body))
    })
}

fn parse_track(entry: &[u8]) -> Option<(SubtitleTrack, Compression)> {
    let mut number = None;
    let mut kind = None;
    let mut codec_id = String::new();
    let mut language = None;
    let mut bcp47 = None;
    let mut name = None;
    let mut forced = false;
    let mut compression = Compression::None;
    for (id, body) in children(entry) {
        match id {
            TRACK_NUMBER => number = Some(uint(body)),
            TRACK_TYPE => kind = Some(uint(body)),
            CODEC_ID => {
                codec_id = String::from_utf8_lossy(body)
                    .trim_end_matches('\0')
                    .to_owned()
            }
            LANGUAGE => {
                language = Some(
                    String::from_utf8_lossy(body)
                        .trim_end_matches('\0')
                        .to_owned(),
                )
            }
            LANGUAGE_BCP47 => {
                bcp47 = Some(
                    String::from_utf8_lossy(body)
                        .trim_end_matches('\0')
                        .to_owned(),
                )
            }
            NAME => name = Some(String::from_utf8_lossy(body).into_owned()),
            FLAG_FORCED => forced = uint(body) == 1,
            CONTENT_ENCODINGS => compression = parse_encodings(body),
            _ => {}
        }
    }
    if kind != Some(SUBTITLE_TRACK_TYPE) {
        return None;
    }
    let track = SubtitleTrack {
        number: number?,
        codec: SubtitleCodec::from_id(&codec_id),
        codec_id,
        language: bcp47.or(language),
        name,
        forced,
        timeline: Timeline::default(),
    };
    Some((track, compression))
}

fn parse_encodings(data: &[u8]) -> Compression {
    let mut result = Compression::None;
    for (id, encoding) in children(data) {
        if id != CONTENT_ENCODING {
            continue;
        }
        for (id, compression) in children(encoding) {
            if id != CONTENT_COMPRESSION {
                continue;
            }
            let mut algo = 0;
            let mut settings = Vec::new();
            for (id, body) in children(compression) {
                match id {
                    CONTENT_COMP_ALGO => algo = uint(body),
                    CONTENT_COMP_SETTINGS => settings = body.to_vec(),
                    _ => {}
                }
            }
            result = match algo {
                0 => Compression::Zlib,
                3 => Compression::HeaderStrip(settings),
                _ => Compression::Unsupported,
            };
        }
    }
    result
}

fn decompress(payload: &[u8], c: &Compression) -> Option<Vec<u8>> {
    match c {
        Compression::None => Some(payload.to_vec()),
        Compression::Zlib => decompress_to_vec_zlib_with_limit(payload, 1 << 20).ok(),
        Compression::HeaderStrip(prefix) => Some([prefix.as_slice(), payload].concat()),
        Compression::Unsupported => None,
    }
}

/// PGS: whether this display set shows something (`true`) or clears the
/// screen (`false`); `None` if it has no composition segment.
fn pgs_shows(data: &[u8]) -> Option<bool> {
    let mut at = 0;
    while let (Some(&kind), Some(len)) = (data.get(at), data.get(at + 1..at + 3)) {
        let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
        if kind == 0x16 {
            // Composition: width(2) height(2) rate(1) number(2) state(1)
            // palette flag(1) palette id(1) object count(1).
            return data.get(at + 3 + 10).map(|&objects| objects > 0);
        }
        at += 3 + len;
    }
    None
}

/// Whether an ASS block payload is dialogue (not a sign or drawing).
fn ass_block_is_dialogue(payload: &[u8]) -> bool {
    let text = String::from_utf8_lossy(payload);
    // ReadOrder, Layer, Style, Name, MarginL, MarginR, MarginV, Effect, Text
    let fields: Vec<&str> = text.splitn(9, ',').collect();
    let style = fields.get(2).copied().unwrap_or("");
    let body = fields.get(8).copied().unwrap_or("");
    !subtitle::is_non_dialogue_style(style)
        && !subtitle::is_drawing(body)
        && !body.trim().is_empty()
}

struct Block<'a> {
    track: u64,
    relative: i16,
    lacing: bool,
    payload: &'a [u8],
}

fn parse_block(data: &[u8]) -> Option<Block<'_>> {
    let mut r = Reader {
        inner: io::Cursor::new(data),
    };
    let track = r.size().ok()??;
    let at = usize::try_from(r.inner.position()).ok()?;
    let relative = i16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]);
    let flags = *data.get(at + 2)?;
    Some(Block {
        track,
        relative,
        lacing: flags & 0x06 != 0,
        payload: data.get(at + 3..)?,
    })
}

struct Walker<'t> {
    tracks: &'t mut Vec<TrackState>,
    scale_ns: u64,
}

impl Walker<'_> {
    fn to_ms(&self, ticks: i64) -> i64 {
        let ns = i128::from(ticks).checked_mul(i128::from(self.scale_ns));
        ns.and_then(|ns| i64::try_from(ns / 1_000_000).ok())
            .unwrap_or(i64::MAX)
    }

    fn record(&mut self, data: &[u8], cluster_ts: i64, duration: Option<u64>) {
        let Some(block) = parse_block(data) else {
            return;
        };
        let start = self.to_ms(cluster_ts.saturating_add(i64::from(block.relative)));
        // Timestamps outside a week are corrupt or hostile; ignore the block.
        if !(0..=MAX_TIMESTAMP_MS).contains(&start) {
            return;
        }
        let end = duration
            .and_then(|d| i64::try_from(d).ok())
            .map(|d| start.saturating_add(self.to_ms(d)));
        let Some(state) = self
            .tracks
            .iter_mut()
            .find(|t| t.track.number == block.track)
        else {
            return;
        };
        if block.lacing || state.cues.len() >= MAX_CUES {
            return;
        }
        let Some(payload) = decompress(block.payload, &state.compression) else {
            return;
        };
        match state.track.codec {
            SubtitleCodec::Pgs => match pgs_shows(&payload) {
                Some(true) => {
                    if let Some(open) = state.open_since.replace(start) {
                        state.cues.push(Cue {
                            start: open,
                            end: start,
                        });
                    }
                }
                Some(false) => {
                    if let Some(open) = state.open_since.take() {
                        state.cues.push(Cue {
                            start: open,
                            end: start,
                        });
                    }
                }
                None => {}
            },
            SubtitleCodec::Ass if !ass_block_is_dialogue(&payload) => {}
            _ => {
                let fallback = start.saturating_add(DEFAULT_TEXT_CUE_MS);
                state.cues.push(Cue {
                    start,
                    end: end.unwrap_or(fallback),
                });
            }
        }
    }
}

/// Peek whether the stream starts with an EBML header.
pub fn is_matroska<R: Read + Seek>(r: &mut R) -> io::Result<bool> {
    let mut magic = [0u8; 4];
    r.seek(SeekFrom::Start(0))?;
    let n = r.read(&mut magic)?;
    r.seek(SeekFrom::Start(0))?;
    Ok(n == 4 && u32::from_be_bytes(magic) == EBML)
}

/// Read duration and subtitle timing from a Matroska stream.
pub fn read<R: Read + Seek>(input: R) -> Result<MkvInfo, MkvError> {
    let mut r = Reader { inner: input };
    let file_len = r.inner.seek(SeekFrom::End(0))?;
    r.inner.seek(SeekFrom::Start(0))?;
    let (id, size) = r.header()?;
    if id != EBML {
        return Err(MkvError::NotMatroska);
    }
    r.skip(size.ok_or(MkvError::Malformed("unknown EBML header size"))?)?;
    let (id, size) = r.header()?;
    if id != SEGMENT {
        return Err(MkvError::Malformed("missing segment"));
    }
    let segment_end = size
        .map_or(file_len, |s| {
            r.pos().map_or(file_len, |p| p.saturating_add(s))
        })
        .min(file_len);

    let mut scale_ns: u64 = 1_000_000;
    let mut duration_ticks: Option<f64> = None;
    let mut tracks: Vec<TrackState> = Vec::new();
    let mut pending: Option<(u32, Option<u64>)> = None;

    while r.pos()? < segment_end {
        let (id, size) = match pending.take() {
            Some(h) => h,
            None => match r.header() {
                Ok(h) => h,
                Err(MkvError::Malformed("truncated file")) => break,
                Err(e) => return Err(e),
            },
        };
        match id {
            INFO => {
                let body = r.bytes(
                    size.ok_or(MkvError::Malformed("unknown info size"))?,
                    MAX_ELEMENT_READ,
                )?;
                for (cid, b) in children(&body) {
                    match cid {
                        TIMESTAMP_SCALE => scale_ns = uint(b).max(1),
                        DURATION => duration_ticks = float(b),
                        _ => {}
                    }
                }
            }
            TRACKS => {
                let body = r.bytes(
                    size.ok_or(MkvError::Malformed("unknown tracks size"))?,
                    MAX_ELEMENT_READ,
                )?;
                tracks = children(&body)
                    .filter(|(cid, _)| *cid == TRACK_ENTRY)
                    .filter_map(|(_, entry)| parse_track(entry))
                    .map(|(track, compression)| TrackState {
                        track,
                        compression,
                        cues: Vec::new(),
                        open_since: None,
                    })
                    .collect();
            }
            CLUSTER => {
                if tracks.is_empty() {
                    // No subtitle tracks: the remaining clusters are irrelevant.
                    break;
                }
                let end = size
                    .map(|s| r.pos().map(|p| p.saturating_add(s)))
                    .transpose()?
                    .unwrap_or(segment_end)
                    .min(segment_end);
                let mut walker = Walker {
                    tracks: &mut tracks,
                    scale_ns,
                };
                match walk_cluster(&mut r, end, &mut walker) {
                    Ok(next) => pending = next,
                    // A truncated file still yields the cues read so far.
                    Err(MkvError::Malformed("truncated file")) => break,
                    Err(e) => return Err(e),
                }
            }
            _ => match size {
                Some(s) => r.skip(s)?,
                None => return Err(MkvError::Malformed("unknown-size element")),
            },
        }
    }

    let duration_ms = duration_ticks
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|d| (d * scale_ns as f64 / 1_000_000.0).round() as i64);
    let subtitle_tracks = tracks
        .into_iter()
        .map(|mut s| {
            if s.track.codec.is_text() || s.track.codec == SubtitleCodec::VobSub {
                cap_open_ends(&mut s.cues);
            }
            s.track.timeline = Timeline::new(s.cues);
            s.track
        })
        .collect();
    Ok(MkvInfo {
        duration_ms,
        subtitle_tracks,
    })
}

/// Text cues without durations end when the next one starts.
fn cap_open_ends(cues: &mut [Cue]) {
    cues.sort_unstable();
    for i in 1..cues.len() {
        let Some(next_start) = cues.get(i).map(|c| c.start) else {
            continue;
        };
        if let Some(prev) = cues.get_mut(i - 1)
            && prev.end > next_start
            && next_start > prev.start
            && prev.end - prev.start == DEFAULT_TEXT_CUE_MS
        {
            prev.end = next_start;
        }
    }
}

/// Walk one cluster. Returns a level-1 header that ended an unknown-size
/// cluster, so the caller can continue from it.
fn walk_cluster<R: Read + Seek>(
    r: &mut Reader<R>,
    end: u64,
    walker: &mut Walker<'_>,
) -> Result<Option<(u32, Option<u64>)>, MkvError> {
    let mut cluster_ts: i64 = 0;
    while r.pos()? < end {
        let (id, size) = match r.header() {
            Ok(h) => h,
            Err(MkvError::Malformed("truncated file")) => return Ok(None),
            Err(e) => return Err(e),
        };
        if LEVEL1.contains(&id) {
            return Ok(Some((id, size)));
        }
        let Some(size) = size else {
            return Err(MkvError::Malformed("unknown-size cluster child"));
        };
        match id {
            CLUSTER_TIMESTAMP => {
                cluster_ts = i64::try_from(uint(&r.bytes(size, 8)?)).unwrap_or(0);
            }
            SIMPLE_BLOCK => {
                // Read just enough to see the track number.
                let head = r.bytes(size.min(8), 8)?;
                let wanted = parse_block(&head)
                    .is_some_and(|b| walker.tracks.iter().any(|t| t.track.number == b.track));
                if wanted && size <= MAX_BLOCK_READ {
                    let rest = r.bytes(size - head.len() as u64, MAX_BLOCK_READ)?;
                    walker.record(&[head, rest].concat(), cluster_ts, None);
                } else {
                    r.skip(size - head.len() as u64)?;
                }
            }
            BLOCK_GROUP if size <= MAX_BLOCK_READ => {
                let body = r.bytes(size, MAX_BLOCK_READ)?;
                let mut block = None;
                let mut duration = None;
                for (cid, b) in children(&body) {
                    match cid {
                        BLOCK => block = Some(b),
                        BLOCK_DURATION => duration = Some(uint(b)),
                        _ => {}
                    }
                }
                if let Some(b) = block {
                    walker.record(b, cluster_ts, duration);
                }
            }
            _ => r.skip(size)?,
        }
    }
    Ok(None)
}

/// Minimal Matroska writer for tests and fixtures.
#[doc(hidden)]
pub mod testing {
    fn size(n: usize) -> Vec<u8> {
        let n = n as u64;
        let mut v = (n | (1 << 56)).to_be_bytes().to_vec();
        v[0] = 0x01;
        v
    }

    pub fn element(id: u32, body: &[u8]) -> Vec<u8> {
        let id_bytes: Vec<u8> = id
            .to_be_bytes()
            .into_iter()
            .skip_while(|&b| b == 0)
            .collect();
        [id_bytes, size(body.len()), body.to_vec()].concat()
    }

    fn uint(id: u32, v: u64) -> Vec<u8> {
        element(id, &v.to_be_bytes())
    }

    pub struct Track<'a> {
        pub number: u64,
        pub codec: &'a str,
        pub language: &'a str,
        pub name: Option<&'a str>,
        /// (start ms, duration ms, payload)
        pub blocks: Vec<(i64, i64, Vec<u8>)>,
    }

    /// Build a Matroska file with one video track (no frames needed) and
    /// the given subtitle tracks. Uses 1 ms timestamp ticks and clusters of
    /// 30 seconds, with filler "video" blocks to exercise skipping.
    pub fn mkv(duration_ms: f64, tracks: &[Track]) -> Vec<u8> {
        let mut entries = element(
            0xAE,
            &[
                uint(0xD7, 1),
                uint(0x83, 1),
                element(0x86, b"V_MPEG4/ISO/AVC"),
            ]
            .concat(),
        );
        for t in tracks {
            let mut body = [
                uint(0xD7, t.number),
                uint(0x83, 0x11),
                element(0x86, t.codec.as_bytes()),
                element(0x22B59C, t.language.as_bytes()),
            ]
            .concat();
            if let Some(n) = t.name {
                body.extend(element(0x536E, n.as_bytes()));
            }
            entries.extend(element(0xAE, &body));
        }
        let info = element(
            0x1549A966,
            &[
                uint(0x2AD7B1, 1_000_000),
                element(0x4489, &duration_ms.to_be_bytes()),
            ]
            .concat(),
        );
        let mut clusters = Vec::new();
        let mut cluster_start = 0i64;
        while (cluster_start as f64) < duration_ms {
            let mut body = uint(0xE7, cluster_start as u64);
            // Filler video frame.
            body.extend(element(
                0xA3,
                &[&[0x81u8, 0, 0, 0x80][..], &[0u8; 64][..]].concat(),
            ));
            for t in tracks {
                for (start, dur, payload) in &t.blocks {
                    if *start >= cluster_start && *start < cluster_start + 30_000 {
                        let rel = ((start - cluster_start) as i16).to_be_bytes();
                        let block = [
                            vec![0x80 | t.number as u8],
                            rel.to_vec(),
                            vec![0],
                            payload.clone(),
                        ]
                        .concat();
                        body.extend(element(
                            0xA0,
                            &[element(0xA1, &block), uint(0x9B, *dur as u64)].concat(),
                        ));
                    }
                }
            }
            clusters.extend(element(0x1F43B675, &body));
            cluster_start += 30_000;
        }
        let segment = [info, element(0x1654AE6B, &entries), clusters].concat();
        [
            element(0x1A45DFA3, &element(0x4282, b"matroska")),
            element(0x18538067, &segment),
        ]
        .concat()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Track, mkv};
    use super::*;
    use std::io::Cursor;

    fn text_blocks(n: i64) -> Vec<(i64, i64, Vec<u8>)> {
        (0..n)
            .map(|i| {
                (
                    5_000 + i * 7_000,
                    2_000,
                    format!("{i},0,Default,,0,0,0,,Line {i}").into_bytes(),
                )
            })
            .collect()
    }

    #[test]
    fn reads_duration_and_ass_track() {
        let mut blocks = text_blocks(40);
        blocks.push((
            6_000,
            3_000,
            b"99,0,Signs,,0,0,0,,{\\pos(1,1)}SIGN".to_vec(),
        ));
        let file = mkv(
            300_000.0,
            &[Track {
                number: 3,
                codec: "S_TEXT/ASS",
                language: "eng",
                name: Some("Full"),
                blocks,
            }],
        );
        let info = read(Cursor::new(file)).unwrap();
        assert_eq!(info.duration_ms, Some(300_000));
        let track = &info.subtitle_tracks[0];
        assert_eq!(
            (track.number, track.codec, track.language.as_deref()),
            (3, SubtitleCodec::Ass, Some("eng"))
        );
        assert_eq!(track.timeline.len(), 40, "signs must be filtered");
        assert_eq!(
            track.timeline.cues()[1],
            Cue {
                start: 12_000,
                end: 14_000
            }
        );
        assert!(!track.is_signs_only());
    }

    #[test]
    fn reads_pgs_show_and_clear() {
        let show = vec![0x16, 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        let clear = vec![0x16, 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let blocks = vec![
            (1_000, 0, show.clone()),
            (3_000, 0, clear.clone()),
            (5_000, 0, show),
            (8_000, 0, clear),
        ];
        let file = mkv(
            10_000.0,
            &[Track {
                number: 2,
                codec: "S_HDMV/PGS",
                language: "eng",
                name: None,
                blocks,
            }],
        );
        let info = read(Cursor::new(file)).unwrap();
        assert_eq!(
            info.subtitle_tracks[0].timeline.cues(),
            &[
                Cue {
                    start: 1_000,
                    end: 3_000
                },
                Cue {
                    start: 5_000,
                    end: 8_000
                }
            ]
        );
    }

    #[test]
    fn rejects_non_matroska_and_truncation() {
        assert!(matches!(
            read(Cursor::new(b"not a video file".to_vec())),
            Err(MkvError::NotMatroska) | Err(MkvError::Malformed(_))
        ));
        let file = mkv(
            300_000.0,
            &[Track {
                number: 3,
                codec: "S_TEXT/UTF8",
                language: "eng",
                name: None,
                blocks: text_blocks(40),
            }],
        );
        // A truncated download still yields what was readable.
        let cut = file[..file.len() * 2 / 3].to_vec();
        let info = read(Cursor::new(cut)).unwrap();
        assert!(info.subtitle_tracks[0].timeline.len() > 10);
        assert!(read(Cursor::new(Vec::new())).is_err());
    }

    #[test]
    fn signs_tracks_are_flagged() {
        let file = mkv(
            10_000.0,
            &[Track {
                number: 2,
                codec: "S_TEXT/ASS",
                language: "eng",
                name: Some("Signs & Songs"),
                blocks: vec![],
            }],
        );
        assert!(read(Cursor::new(file)).unwrap().subtitle_tracks[0].is_signs_only());
    }
}

#[cfg(test)]
mod hostile {
    use super::*;

    #[test]
    fn extreme_timestamps_do_not_overflow() {
        let mut tracks = vec![TrackState {
            track: SubtitleTrack {
                number: 1,
                codec: SubtitleCodec::Text,
                codec_id: "S_TEXT/UTF8".into(),
                language: None,
                name: None,
                forced: false,
                timeline: Timeline::default(),
            },
            compression: Compression::None,
            cues: Vec::new(),
            open_since: None,
        }];
        let block = [0x81, 0x7F, 0xFF, 0x00, b'x'];
        for scale_ns in [1, 1_000_000, u64::MAX] {
            let mut w = Walker {
                tracks: &mut tracks,
                scale_ns,
            };
            w.record(&block, i64::MAX, Some(u64::MAX));
            w.record(&block, i64::MIN, None);
            w.record(&block, 0, Some(u64::MAX));
        }
        for c in &tracks[0].cues {
            assert!(c.start >= 0 && c.start <= MAX_TIMESTAMP_MS && c.end >= c.start);
        }
    }
}
