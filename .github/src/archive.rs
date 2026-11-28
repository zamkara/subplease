//! Safe extraction of subtitle files from downloaded archives.
//!
//! Only reading into memory is supported; entry names are never used as
//! output paths. Limits guard against ZIP bombs and malformed archives.

use miniz_oxide::inflate::{TINFLStatus, decompress_to_vec_with_limit};

/// Maximum accepted archive size.
pub const MAX_ARCHIVE_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 2_000;
const MAX_ENTRY_BYTES: usize = crate::subtitle::MAX_SUBTITLE_BYTES;
const MAX_TOTAL_BYTES: usize = 96 * 1024 * 1024;
/// Highest plausible compression ratio for subtitle text.
const MAX_RATIO: usize = 120;

/// File extensions treated as subtitles inside archives.
pub const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt"];
/// Recognised subtitle formats that subplease cannot use.
const UNSUPPORTED_SUBTITLES: &[&str] = &[
    "sub", "idx", "sup", "smi", "sami", "txt", "ttml", "dfxp", "usf", "mpl",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveError {
    TooLarge,
    Malformed(&'static str),
    /// RAR, 7z and other formats with no pure-Rust reader here.
    UnsupportedContainer(&'static str),
    Zip64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    Encrypted,
    UnsupportedCompression(u16),
    UnsafeName,
    UnsupportedFormat(String),
    TooLarge,
    SuspiciousRatio,
    Corrupt,
    NotSubtitle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extracted {
    pub entries: Vec<Entry>,
    pub skipped: Vec<(String, SkipReason)>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn unsafe_name(name: &str) -> bool {
    name.contains('\0')
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.get(1..2) == Some(":")
        || name.split(['/', '\\']).any(|part| part == "..")
}

fn sniff_container(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"Rar!\x1a\x07") {
        Some("RAR")
    } else if data.starts_with(b"7z\xbc\xaf\x27\x1c") {
        Some("7z")
    } else if data.starts_with(&[0x1f, 0x8b]) {
        Some("gzip")
    } else {
        None
    }
}

struct CentralEntry {
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    compressed: usize,
    uncompressed: usize,
    local_offset: usize,
}

fn find_eocd(data: &[u8]) -> Option<usize> {
    let floor = data.len().saturating_sub(22 + 65_535);
    (floor..=data.len().checked_sub(22)?)
        .rev()
        .find(|&i| u32_at(data, i) == Some(0x0605_4b50))
}

fn central_directory(data: &[u8]) -> Result<Vec<CentralEntry>, ArchiveError> {
    let eocd = find_eocd(data).ok_or(ArchiveError::Malformed("no end of central directory"))?;
    let count = usize::from(u16_at(data, eocd + 10).ok_or(ArchiveError::Malformed("truncated"))?);
    let size = u32_at(data, eocd + 12).ok_or(ArchiveError::Malformed("truncated"))?;
    let offset = u32_at(data, eocd + 16).ok_or(ArchiveError::Malformed("truncated"))?;
    if count == 0xFFFF || size == u32::MAX || offset == u32::MAX {
        return Err(ArchiveError::Zip64);
    }
    if count > MAX_ENTRIES {
        return Err(ArchiveError::TooLarge);
    }
    let mut at = usize::try_from(offset).map_err(|_| ArchiveError::Malformed("offset"))?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(data, at) != Some(0x0201_4b50) {
            return Err(ArchiveError::Malformed("bad central directory entry"));
        }
        let field =
            |rel: usize| u16_at(data, at + rel).ok_or(ArchiveError::Malformed("truncated entry"));
        let field32 =
            |rel: usize| u32_at(data, at + rel).ok_or(ArchiveError::Malformed("truncated entry"));
        let flags = field(8)?;
        let method = field(10)?;
        let crc = field32(16)?;
        let compressed = field32(20)?;
        let uncompressed = field32(24)?;
        let name_len = usize::from(field(28)?);
        let extra_len = usize::from(field(30)?);
        let comment_len = usize::from(field(32)?);
        let local = field32(42)?;
        if compressed == u32::MAX || uncompressed == u32::MAX || local == u32::MAX {
            return Err(ArchiveError::Zip64);
        }
        let raw_name = data
            .get(at + 46..at + 46 + name_len)
            .ok_or(ArchiveError::Malformed("truncated name"))?;
        let to_usize = |v: u32| usize::try_from(v).map_err(|_| ArchiveError::Malformed("size"));
        entries.push(CentralEntry {
            name: String::from_utf8_lossy(raw_name).into_owned(),
            flags,
            method,
            crc,
            compressed: to_usize(compressed)?,
            uncompressed: to_usize(uncompressed)?,
            local_offset: to_usize(local)?,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

fn read_entry(data: &[u8], e: &CentralEntry) -> Result<Vec<u8>, SkipReason> {
    if e.flags & 1 != 0 {
        return Err(SkipReason::Encrypted);
    }
    if e.uncompressed > MAX_ENTRY_BYTES {
        return Err(SkipReason::TooLarge);
    }
    if e.uncompressed > 1_000_000 && e.uncompressed > e.compressed.saturating_mul(MAX_RATIO) {
        return Err(SkipReason::SuspiciousRatio);
    }
    let local = e.local_offset;
    if u32_at(data, local) != Some(0x0403_4b50) {
        return Err(SkipReason::Corrupt);
    }
    let name_len = usize::from(u16_at(data, local + 26).ok_or(SkipReason::Corrupt)?);
    let extra_len = usize::from(u16_at(data, local + 28).ok_or(SkipReason::Corrupt)?);
    let start = local + 30 + name_len + extra_len;
    let body = data
        .get(start..start + e.compressed)
        .ok_or(SkipReason::Corrupt)?;
    let out = match e.method {
        0 => body.to_vec(),
        8 => match decompress_to_vec_with_limit(body, MAX_ENTRY_BYTES) {
            Ok(v) => v,
            Err(err) if err.status == TINFLStatus::HasMoreOutput => {
                return Err(SkipReason::TooLarge);
            }
            Err(_) => return Err(SkipReason::Corrupt),
        },
        other => return Err(SkipReason::UnsupportedCompression(other)),
    };
    if out.len() != e.uncompressed || crc32(&out) != e.crc {
        return Err(SkipReason::Corrupt);
    }
    Ok(out)
}

/// Whether bytes look like a bare subtitle file rather than an archive.
fn looks_like_subtitle(data: &[u8]) -> bool {
    let head = &data[..data.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    text.contains("-->") || text.contains("[Script Info]") || text.contains("[Events]")
}

/// Extract subtitle entries. `fallback_name` names a download that is a
/// bare subtitle file instead of an archive.
pub fn extract(data: &[u8], fallback_name: &str) -> Result<Extracted, ArchiveError> {
    if data.len() > MAX_ARCHIVE_BYTES {
        return Err(ArchiveError::TooLarge);
    }
    if let Some(kind) = sniff_container(data) {
        return Err(ArchiveError::UnsupportedContainer(kind));
    }
    if !data.starts_with(b"PK") {
        if looks_like_subtitle(data) {
            return Ok(Extracted {
                entries: vec![Entry {
                    name: fallback_name.to_owned(),
                    data: data.to_vec(),
                }],
                skipped: Vec::new(),
            });
        }
        return Err(ArchiveError::Malformed("not a ZIP archive"));
    }
    let mut result = Extracted::default();
    let mut total = 0usize;
    for e in central_directory(data)? {
        if e.name.ends_with('/') {
            continue;
        }
        let ext = extension(&e.name);
        if unsafe_name(&e.name) {
            result.skipped.push((e.name, SkipReason::UnsafeName));
            continue;
        }
        if !SUBTITLE_EXTENSIONS.contains(&ext.as_str()) {
            if UNSUPPORTED_SUBTITLES.contains(&ext.as_str()) {
                result
                    .skipped
                    .push((e.name, SkipReason::UnsupportedFormat(ext)));
            }
            continue;
        }
        match read_entry(data, &e) {
            Ok(bytes) => {
                total += bytes.len();
                if total > MAX_TOTAL_BYTES {
                    return Err(ArchiveError::TooLarge);
                }
                result.entries.push(Entry {
                    name: e.name,
                    data: bytes,
                });
            }
            Err(reason) => result.skipped.push((e.name, reason)),
        }
    }
    result.entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(result)
}

/// Minimal ZIP writer for tests and fixtures.
#[doc(hidden)]
pub mod testing {
    /// Build a ZIP with the given entries; `deflate` compresses them.
    pub fn zip(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let body = if deflate {
                miniz_oxide::deflate::compress_to_vec(data, 6)
            } else {
                data.to_vec()
            };
            let method: u16 = if deflate { 8 } else { 0 };
            let crc = super::crc32(data);
            let offset = out.len() as u32;
            let mut header = Vec::new();
            header.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            header.extend_from_slice(&[20, 0, 0, 0]);
            header.extend_from_slice(&method.to_le_bytes());
            header.extend_from_slice(&[0, 0, 0, 0]);
            header.extend_from_slice(&crc.to_le_bytes());
            header.extend_from_slice(&(body.len() as u32).to_le_bytes());
            header.extend_from_slice(&(data.len() as u32).to_le_bytes());
            header.extend_from_slice(&(name.len() as u16).to_le_bytes());
            header.extend_from_slice(&[0, 0]);
            out.extend_from_slice(&header);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&body);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0, 0, 0, 0]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testing::zip;
    use super::*;

    const SRT: &[u8] = b"1\n00:00:01,000 --> 00:00:02,000\nhi\n";

    #[test]
    fn extracts_stored_and_deflated() {
        for deflate in [false, true] {
            let z = zip(
                &[
                    ("b/Show.S01E02.srt", SRT),
                    ("a.ass", b"[Script Info]\n"),
                    ("notes.nfo", b"x"),
                ],
                deflate,
            );
            let x = extract(&z, "x").unwrap();
            let names: Vec<_> = x.entries.iter().map(|e| e.name.as_str()).collect();
            assert_eq!(names, ["a.ass", "b/Show.S01E02.srt"]);
            assert_eq!(x.entries[1].data, SRT);
            assert!(x.skipped.is_empty());
        }
    }

    #[test]
    fn skips_unsafe_and_unsupported() {
        let z = zip(
            &[
                ("../evil.srt", SRT),
                ("/abs.srt", SRT),
                ("C:/x.srt", SRT),
                ("movie.sub", b"x"),
                ("ok.srt", SRT),
            ],
            false,
        );
        let x = extract(&z, "x").unwrap();
        assert_eq!(x.entries.len(), 1);
        assert_eq!(
            x.skipped
                .iter()
                .filter(|s| s.1 == SkipReason::UnsafeName)
                .count(),
            3
        );
        assert!(x.skipped.contains(&(
            "movie.sub".into(),
            SkipReason::UnsupportedFormat("sub".into())
        )));
    }

    #[test]
    fn detects_corruption_and_bombs() {
        let mut z = zip(&[("a.srt", SRT)], false);
        if let Some(p) = z.windows(SRT.len()).position(|w| w == SRT) {
            z[p] ^= 0xFF;
        }
        assert_eq!(
            extract(&z, "x").unwrap().skipped,
            vec![("a.srt".into(), SkipReason::Corrupt)]
        );
        let big = vec![b'a'; MAX_ENTRY_BYTES + 1];
        let z = zip(&[("big.srt", &big)], true);
        let x = extract(&z, "x").unwrap();
        assert!(matches!(x.skipped.first(), Some((_, SkipReason::TooLarge))));
        let bomb = vec![b'a'; 5_000_000];
        let z = zip(&[("bomb.srt", &bomb)], true);
        assert!(matches!(
            extract(&z, "x").unwrap().skipped.first(),
            Some((_, SkipReason::SuspiciousRatio))
        ));
    }

    #[test]
    fn rejects_other_containers_and_garbage() {
        assert_eq!(
            extract(b"Rar!\x1a\x07\x00rest", "x"),
            Err(ArchiveError::UnsupportedContainer("RAR"))
        );
        assert!(matches!(
            extract(b"PK\x03\x04garbage", "x"),
            Err(ArchiveError::Malformed(_))
        ));
        assert!(matches!(
            extract(b"<html>", "x"),
            Err(ArchiveError::Malformed(_))
        ));
        let truncated = &zip(&[("a.srt", SRT)], false)[..40];
        assert!(extract(truncated, "x").is_err());
    }

    #[test]
    fn accepts_bare_subtitle_download() {
        let x = extract(SRT, "12345.srt").unwrap();
        assert_eq!(
            x.entries,
            vec![Entry {
                name: "12345.srt".into(),
                data: SRT.to_vec()
            }]
        );
    }

    #[test]
    fn crc_known_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
