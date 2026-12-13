//! Read only the capture fields needed to organize this import. Large TIFF
//! containers (notably NEF) must never go through an EXIF read-to-end path.
use super::extension_role;
use chrono::{DateTime, Datelike};
use std::{
    fs,
    hash::{DefaultHasher, Hasher},
    io::{self, BufReader, Read, Seek, SeekFrom},
};

#[cfg(test)]
#[path = "capture_meter.rs"]
mod tests;

pub(super) const HEADER_WINDOW: usize = 4096;

/// An inequality filter only. Matching headers are never proof of a duplicate.
pub(super) fn prefix_hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(&bytes[..HEADER_WINDOW]);
    hasher.finish()
}
const EXIF_READ_BUDGET: usize = 256 * 1024;
const VIDEO_META_BUDGET: usize = 256 * 1024;

/// The underlying parser uses tiny absolute seeks between IFD fields. Keep
/// those inside one reusable window and cap the physical bytes charged to it.
struct Window<R: Read + Seek> {
    reader: BufReader<Limited<R>>,
    size: u64,
    pos: u64,
}

#[derive(Default)]
pub(super) struct Header {
    pub day: Option<String>,
    pub prefix: Option<u64>,
}

struct Limited<R> {
    input: R,
    remaining: usize,
    at_start: bool,
    prefix: Option<u64>,
}

impl<R> Limited<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            remaining: EXIF_READ_BUDGET,
            at_start: true,
            prefix: None,
        }
    }
}

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.remaining.min(buf.len());
        if count == 0 && !buf.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Import header limit exceeded",
            ));
        }
        let n = self.input.read(&mut buf[..count])?;
        // Reuse the bytes fetched by the date parser; never read more just
        // for this hint. Short reads disable the filter for this file.
        if self.at_start && n >= HEADER_WINDOW {
            self.prefix = Some(prefix_hash(&buf[..n]));
        }
        self.at_start = false;
        self.remaining -= n;
        Ok(n)
    }
}

impl<R: Seek> Seek for Limited<R> {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let pos = self.input.seek(style)?;
        self.at_start = pos == 0;
        Ok(pos)
    }
}

impl<R: Read + Seek> Read for Window<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for Window<R> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(value) => Some(value),
            SeekFrom::Current(offset) => self.pos.checked_add_signed(offset),
            SeekFrom::End(offset) => self.size.checked_add_signed(offset),
        }
        .filter(|value| *value <= self.size)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Header outside input"))?;
        let shift = i64::try_from(i128::from(target) - i128::from(self.pos))
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Header offset overflow"))?;
        self.reader.seek_relative(shift)?;
        self.pos = target;
        Ok(target)
    }
}

pub(super) fn probe(file: &mut fs::File, key: &str, size: u64) -> Header {
    let role = extension_role(key);
    if matches!(role.as_str(), "mp4" | "mov" | "m4v" | "3gp") {
        return Header {
            day: quicktime_capture_day(file, size),
            prefix: None,
        };
    }
    still_header(file, &role, size)
}

fn still_header(input: impl Read + Seek, role: &str, size: u64) -> Header {
    let mut reader = Window {
        reader: BufReader::with_capacity(HEADER_WINDOW, Limited::new(input)),
        size,
        pos: 0,
    };
    let day = still_day(&mut reader, role, size);
    Header {
        day,
        prefix: reader.reader.get_ref().prefix,
    }
}

fn still_day(reader: &mut Window<impl Read + Seek>, role: &str, size: u64) -> Option<String> {
    // Preserve support for the two EXIF containers not handled by capture_time.
    if matches!(role, "png" | "webp") {
        let exif = exif::Reader::new()
            .read_from_container(&mut reader.reader)
            .ok()?;
        let field = exif.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)?;
        let exif::Value::Ascii(values) = &field.value else {
            return None;
        };
        let text = std::str::from_utf8(values.first()?).ok()?;
        return chrono::NaiveDate::parse_from_str(text.get(..10)?, "%Y:%m:%d")
            .ok()
            .map(|day| day.format("%Y-%m-%d").to_string());
    }
    let captured = neb_core::capture_time::read(reader, size).ok()?;
    captured.captured_at.get(..10).map(str::to_owned)
}

/// Bounded ISO-BMFF / QuickTime `moov` atom seek for video capture day.
/// Skips `mdat` payloads via `Seek`, reading at most `VIDEO_META_BUDGET` bytes.
fn quicktime_capture_day(file: &mut fs::File, size: u64) -> Option<String> {
    const QT_EPOCH_OFFSET: u64 = 2_082_844_800; // 1904-01-01 .. 1970-01-01
    let mut offset = 0u64;
    let mut budget = VIDEO_META_BUDGET;
    for _ in 0..256 {
        if offset + 8 > size || budget < 8 {
            break;
        }
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut head = [0u8; 8];
        file.read_exact(&mut head).ok()?;
        budget -= 8;
        let raw_size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64;
        let fourcc = &head[4..8];
        let (header_len, box_size) = if raw_size == 1 {
            if offset + 16 > size || budget < 8 {
                break;
            }
            let mut ext = [0u8; 8];
            file.read_exact(&mut ext).ok()?;
            budget -= 8;
            (16u64, u64::from_be_bytes(ext))
        } else if raw_size == 0 {
            (8u64, size - offset)
        } else {
            (8u64, raw_size)
        };
        if box_size < header_len || offset.saturating_add(box_size) > size {
            break;
        }
        if fourcc == b"moov" {
            let payload_len = (box_size - header_len).min(budget as u64) as usize;
            let mut moov = vec![0u8; payload_len];
            file.read_exact(&mut moov).ok()?;
            if let Some(day) = parse_quicktime_iso_date_in_moov(&moov) {
                return Some(day);
            }
            if let Some(qt_secs) = parse_mvhd_creation_time(&moov) {
                if qt_secs > QT_EPOCH_OFFSET + 31_536_000 {
                    let unix_secs = (qt_secs - QT_EPOCH_OFFSET) as i64;
                    if let Some(dt) = DateTime::from_timestamp(unix_secs, 0) {
                        if (1971..=2100).contains(&dt.year()) {
                            return Some(dt.format("%Y-%m-%d").to_string());
                        }
                    }
                }
            }
            return None;
        }
        offset += box_size;
    }
    None
}

fn parse_quicktime_iso_date_in_moov(moov: &[u8]) -> Option<String> {
    let needle = b"com.apple.quicktime.creationdate";
    let _pos = moov.windows(needle.len()).position(|w| w == needle)?;
    // Scan ISO-8601 `YYYY-MM-DDT` strings inside `moov` metadata atoms.
    for window in moov.windows(11) {
        if window[4] == b'-' && window[7] == b'-' && window[10] == b'T' {
            if let Ok(day_str) = std::str::from_utf8(&window[..10]) {
                if let Ok(date) = chrono::NaiveDate::parse_from_str(day_str, "%Y-%m-%d") {
                    if (1971..=2100).contains(&date.year()) {
                        return Some(date.format("%Y-%m-%d").to_string());
                    }
                }
            }
        }
    }
    None
}

fn parse_mvhd_creation_time(moov: &[u8]) -> Option<u64> {
    let mut offset = 0usize;
    while offset + 8 <= moov.len() {
        let box_size = u32::from_be_bytes([
            moov[offset],
            moov[offset + 1],
            moov[offset + 2],
            moov[offset + 3],
        ]) as usize;
        if box_size < 8 || offset + box_size > moov.len() {
            break;
        }
        if &moov[offset + 4..offset + 8] == b"mvhd" {
            let body = &moov[offset + 8..offset + box_size];
            let version = *body.first()?;
            if version == 0 && body.len() >= 8 {
                return Some(u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as u64);
            } else if version == 1 && body.len() >= 12 {
                return Some(u64::from_be_bytes([
                    body[4], body[5], body[6], body[7], body[8], body[9], body[10], body[11],
                ]));
            }
            return None;
        }
        offset += box_size;
    }
    None
}
