//! Text decoding for subtitle files.
//!
//! Supported: UTF-8 (with or without BOM), UTF-16 LE/BE with BOM, and
//! Windows-1252 for Latin-script languages. Other legacy code pages are
//! rejected instead of being decoded into mojibake.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    Empty,
    Binary,
    UnsupportedEncoding,
}

#[derive(Debug, Clone)]
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
}

/// Windows-1252 code points for bytes 0x80..=0x9F; `None` marks bytes
/// undefined in the code page.
const CP1252_HIGH: [Option<char>; 32] = [
    Some('€'),
    None,
    Some('‚'),
    Some('ƒ'),
    Some('„'),
    Some('…'),
    Some('†'),
    Some('‡'),
    Some('ˆ'),
    Some('‰'),
    Some('Š'),
    Some('‹'),
    Some('Œ'),
    None,
    Some('Ž'),
    None,
    None,
    Some('‘'),
    Some('’'),
    Some('“'),
    Some('”'),
    Some('•'),
    Some('–'),
    Some('—'),
    Some('˜'),
    Some('™'),
    Some('š'),
    Some('›'),
    Some('œ'),
    None,
    Some('ž'),
    Some('Ÿ'),
];

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, DecodeError> {
    let units = bytes.as_chunks::<2>().0.iter().map(|&pair| {
        if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| DecodeError::UnsupportedEncoding)
}

fn decode_cp1252(bytes: &[u8]) -> Option<String> {
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => CP1252_HIGH[usize::from(b - 0x80)],
            _ => Some(char::from(b)),
        })
        .collect()
}

/// Decode subtitle bytes. `allow_latin_legacy` permits Windows-1252 when the
/// file is not valid Unicode.
pub fn decode(bytes: &[u8], allow_latin_legacy: bool) -> Result<Decoded, DecodeError> {
    if bytes.is_empty() {
        return Err(DecodeError::Empty);
    }
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let text = std::str::from_utf8(rest).map_err(|_| DecodeError::UnsupportedEncoding)?;
        (text.to_owned(), Encoding::Utf8Bom)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        (decode_utf16(rest, true)?, Encoding::Utf16Le)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        (decode_utf16(rest, false)?, Encoding::Utf16Be)
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        (text.to_owned(), Encoding::Utf8)
    } else if allow_latin_legacy {
        let text = decode_cp1252(bytes).ok_or(DecodeError::UnsupportedEncoding)?;
        (text, Encoding::Windows1252)
    } else {
        return Err(DecodeError::UnsupportedEncoding);
    };
    let controls = text
        .chars()
        .filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{feff}'))
        .count();
    if controls * 100 > text.chars().count().max(1) {
        return Err(DecodeError::Binary);
    }
    Ok(Decoded { text, encoding })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_unicode_variants() {
        let d = decode("héllo".as_bytes(), false).unwrap();
        assert_eq!((d.text.as_str(), d.encoding), ("héllo", Encoding::Utf8));
        let d = decode(&[0xEF, 0xBB, 0xBF, b'h', b'i'], false).unwrap();
        assert_eq!((d.text.as_str(), d.encoding), ("hi", Encoding::Utf8Bom));
        let d = decode(&[0xFF, 0xFE, b'h', 0, b'i', 0], false).unwrap();
        assert_eq!((d.text.as_str(), d.encoding), ("hi", Encoding::Utf16Le));
        let d = decode(&[0xFE, 0xFF, 0, b'h', 0, b'i'], false).unwrap();
        assert_eq!((d.text.as_str(), d.encoding), ("hi", Encoding::Utf16Be));
    }

    #[test]
    fn legacy_only_when_allowed() {
        let bytes = [b'c', b'a', b'f', 0xE9, b' ', 0x93, b'x', 0x94];
        assert_eq!(
            decode(&bytes, false).unwrap_err(),
            DecodeError::UnsupportedEncoding
        );
        let d = decode(&bytes, true).unwrap();
        assert_eq!(
            (d.text.as_str(), d.encoding),
            ("café “x”", Encoding::Windows1252)
        );
        // 0x81 is undefined in Windows-1252.
        assert_eq!(
            decode(&[b'a', 0x81], true).unwrap_err(),
            DecodeError::UnsupportedEncoding
        );
    }

    #[test]
    fn rejects_empty_and_binary() {
        assert_eq!(decode(b"", true).unwrap_err(), DecodeError::Empty);
        assert_eq!(
            decode(&[0, 1, 2, 3, 4, b'a'], true).unwrap_err(),
            DecodeError::Binary
        );
    }
}
