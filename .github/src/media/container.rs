//! Duration readers for MP4/QuickTime and AVI containers.

use std::io::{self, Read, Seek, SeekFrom};

fn read_array<const N: usize, R: Read>(r: &mut R) -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// Whether the stream looks like ISO-BMFF (MP4, M4V, MOV).
pub fn is_mp4<R: Read + Seek>(r: &mut R) -> io::Result<bool> {
    r.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 8];
    let n = r.read(&mut head)?;
    r.seek(SeekFrom::Start(0))?;
    Ok(n == 8 && matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free"))
}

/// Iterate boxes between `start` and `end`, returning (type, body start,
/// body end) for the first box of type `wanted`.
fn find_box<R: Read + Seek>(
    r: &mut R,
    start: u64,
    end: u64,
    wanted: &[u8; 4],
) -> io::Result<Option<(u64, u64)>> {
    let mut at = start;
    while at + 8 <= end {
        r.seek(SeekFrom::Start(at))?;
        let size = u64::from(u32::from_be_bytes(read_array::<4, _>(r)?));
        let kind: [u8; 4] = read_array(r)?;
        let (header, total) = match size {
            0 => (8, end - at),
            1 => (16, u64::from_be_bytes(read_array::<8, _>(r)?)),
            n => (8, n),
        };
        if total < header || at.saturating_add(total) > end {
            return Ok(None);
        }
        if &kind == wanted {
            return Ok(Some((at + header, at + total)));
        }
        at += total;
    }
    Ok(None)
}

/// Movie duration from the `mvhd` box, in milliseconds.
pub fn mp4_duration<R: Read + Seek>(r: &mut R) -> io::Result<Option<i64>> {
    let len = r.seek(SeekFrom::End(0))?;
    let Some((moov_start, moov_end)) = find_box(r, 0, len, b"moov")? else {
        return Ok(None);
    };
    let Some((mvhd, _)) = find_box(r, moov_start, moov_end, b"mvhd")? else {
        return Ok(None);
    };
    r.seek(SeekFrom::Start(mvhd))?;
    let version = read_array::<4, _>(r)?[0];
    let (timescale, duration) = if version == 1 {
        let _times: [u8; 16] = read_array(r)?;
        (
            u32::from_be_bytes(read_array(r)?),
            u64::from_be_bytes(read_array(r)?),
        )
    } else {
        let _times: [u8; 8] = read_array(r)?;
        (
            u32::from_be_bytes(read_array(r)?),
            u64::from(u32::from_be_bytes(read_array(r)?)),
        )
    };
    if timescale == 0 || duration == 0 || duration == u64::from(u32::MAX) || duration == u64::MAX {
        return Ok(None);
    }
    Ok(i64::try_from(u128::from(duration) * 1000 / u128::from(timescale)).ok())
}

/// Whether the stream is a RIFF AVI file.
pub fn is_avi<R: Read + Seek>(r: &mut R) -> io::Result<bool> {
    r.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 12];
    let n = r.read(&mut head)?;
    r.seek(SeekFrom::Start(0))?;
    Ok(n == 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"AVI ")
}

/// AVI duration from the main header (`avih`), in milliseconds.
pub fn avi_duration<R: Read + Seek>(r: &mut R) -> io::Result<Option<i64>> {
    // RIFF header (12 bytes), then LIST hdrl, whose first chunk is avih.
    r.seek(SeekFrom::Start(12))?;
    let list: [u8; 4] = read_array(r)?;
    let _size: [u8; 4] = read_array(r)?;
    let hdrl: [u8; 4] = read_array(r)?;
    let avih: [u8; 4] = read_array(r)?;
    let _avih_size: [u8; 4] = read_array(r)?;
    if &list != b"LIST" || &hdrl != b"hdrl" || &avih != b"avih" {
        return Ok(None);
    }
    let fields: [u8; 20] = read_array(r)?;
    let word = |i: usize| {
        fields
            .get(i..i + 4)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    };
    let micros_per_frame = u64::from(word(0));
    let frames = u64::from(word(16));
    if micros_per_frame == 0 || frames == 0 {
        return Ok(None);
    }
    Ok(i64::try_from(micros_per_frame * frames / 1000).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [
            ((body.len() + 8) as u32).to_be_bytes().as_slice(),
            kind,
            body,
        ]
        .concat()
    }

    #[test]
    fn mp4_durations() {
        let mut mvhd = vec![0u8; 4];
        mvhd.extend([0u8; 8]);
        mvhd.extend(1000u32.to_be_bytes());
        mvhd.extend(1_440_000u32.to_be_bytes());
        let file = [
            boxed(b"ftyp", b"isom"),
            boxed(b"mdat", &[0; 100]),
            boxed(b"moov", &boxed(b"mvhd", &mvhd)),
        ]
        .concat();
        let mut c = Cursor::new(file);
        assert!(is_mp4(&mut c).unwrap());
        assert_eq!(mp4_duration(&mut c).unwrap(), Some(1_440_000));

        let mut v1 = vec![1u8, 0, 0, 0];
        v1.extend([0u8; 16]);
        v1.extend(90_000u32.to_be_bytes());
        v1.extend((90_000u64 * 60).to_be_bytes());
        let mut c = Cursor::new(
            [
                boxed(b"ftyp", b"isom"),
                boxed(b"moov", &boxed(b"mvhd", &v1)),
            ]
            .concat(),
        );
        assert_eq!(mp4_duration(&mut c).unwrap(), Some(60_000));
        let mut c = Cursor::new(boxed(b"ftyp", b"isom"));
        assert_eq!(mp4_duration(&mut c).unwrap(), None);
    }

    #[test]
    fn avi_duration_from_header() {
        let mut file = b"RIFF\0\0\0\0AVI LIST\0\0\0\0hdrlavih\x38\0\0\0".to_vec();
        file.extend(41_708u32.to_le_bytes()); // ~23.976 fps
        file.extend([0u8; 12]);
        file.extend(34_500u32.to_le_bytes());
        let mut c = Cursor::new(file);
        assert!(is_avi(&mut c).unwrap());
        assert_eq!(avi_duration(&mut c).unwrap(), Some(1_438_926));
    }
}
