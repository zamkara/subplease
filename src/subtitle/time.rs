//! Timestamp parsing and formatting shared by the subtitle formats.

/// Parse `[H]H:MM:SS[,.:]mmm` or `MM:SS.mmm` into milliseconds.
/// Fractions with one or two digits are scaled (`,5` is 500 ms).
pub fn parse_clock(token: &str) -> Option<i64> {
    let token = token.trim();
    let (clock, fraction) = match token.rfind([',', '.']) {
        Some(pos) => (&token[..pos], Some(&token[pos + 1..])),
        None => {
            // `HH:MM:SS:mmm` uses a colon before the milliseconds.
            let parts: Vec<&str> = token.split(':').collect();
            if parts.len() == 4 {
                let head_len = token.len() - parts.last().map_or(0, |p| p.len()) - 1;
                (&token[..head_len], parts.last().copied())
            } else {
                (token, None)
            }
        }
    };
    let millis = match fraction {
        None => 0,
        Some(f) if !f.is_empty() && f.len() <= 3 && f.bytes().all(|b| b.is_ascii_digit()) => {
            let value: i64 = f.parse().ok()?;
            value * 10_i64.pow(3 - u32::try_from(f.len()).ok()?)
        }
        Some(_) => return None,
    };
    let fields: Vec<&str> = clock.split(':').collect();
    let numbers: Option<Vec<i64>> = fields
        .iter()
        .map(|f| {
            (!f.is_empty() && f.len() <= 3 && f.bytes().all(|b| b.is_ascii_digit()))
                .then(|| f.parse().ok())
                .flatten()
        })
        .collect();
    let (h, m, s) = match numbers?.as_slice() {
        [h, m, s] => (*h, *m, *s),
        [m, s] => (0, *m, *s),
        _ => return None,
    };
    if m >= 60 || s >= 60 {
        return None;
    }
    Some(((h * 60 + m) * 60 + s) * 1000 + millis)
}

/// Format milliseconds as `HH:MM:SS<sep>mmm`. Negative input is clamped.
pub fn format_clock(ms: i64, separator: char) -> String {
    let ms = ms.max(0);
    format!(
        "{:02}:{:02}:{:02}{separator}{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Format milliseconds as ASS time `H:MM:SS.cc`, rounding to centiseconds.
pub fn format_ass(ms: i64) -> String {
    let cs = (ms.max(0) + 5) / 10;
    format!(
        "{}:{:02}:{:02}.{:02}",
        cs / 360_000,
        cs / 6000 % 60,
        cs / 100 % 60,
        cs % 100
    )
}

/// Parse ASS time `H:MM:SS.cc`.
pub fn parse_ass(token: &str) -> Option<i64> {
    parse_clock(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_variants() {
        assert_eq!(parse_clock("00:00:01,000"), Some(1000));
        assert_eq!(parse_clock("01:02:03.456"), Some(3_723_456));
        assert_eq!(parse_clock("1:02:03,5"), Some(3_723_500));
        assert_eq!(parse_clock("00:00:02:250"), Some(2250));
        assert_eq!(parse_clock("02:03.040"), Some(123_040));
        assert_eq!(parse_clock(" 0:00:00.12 "), Some(120));
        assert_eq!(parse_clock("100:00:00,000"), Some(360_000_000));
    }

    #[test]
    fn rejects_garbage() {
        for bad in [
            "",
            "abc",
            "00:61:00,000",
            "00:00:00,1234",
            "1:2:3:4:5",
            "00:00:-1,000",
            "00:00:01,",
        ] {
            assert_eq!(parse_clock(bad), None, "{bad}");
        }
    }

    #[test]
    fn formats() {
        assert_eq!(format_clock(3_723_456, ','), "01:02:03,456");
        assert_eq!(format_clock(-5, ','), "00:00:00,000");
        assert_eq!(format_ass(3_723_456), "1:02:03.46");
        assert_eq!(parse_ass("1:02:03.46"), Some(3_723_460));
    }
}
