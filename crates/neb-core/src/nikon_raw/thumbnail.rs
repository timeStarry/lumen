//! NEF IFD0 can contain a small, uncompressed RGB image. Read only that
//! directory, never follow a SubIFD or decode another full-resolution image.
//! Missing or nonstandard thumbnails must not turn a valid sensor decode into
//! an error. This code is deliberately independent of EXIF tag filtering.

use image::RgbImage;
use std::collections::BTreeMap;

pub(super) fn read(bytes: &[u8], orientation: u16) -> Option<RgbImage> {
    let little = match bytes.get(..2)? {
        b"MM" => false,
        b"II" => true,
        _ => return None,
    };
    let short = if little {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    let long = if little {
        u32::from_le_bytes
    } else {
        u32::from_be_bytes
    };
    let word = |s: &[u8]| Some(short(s.get(..2)?.try_into().ok()?));
    let dword = |s: &[u8]| Some(long(s.get(..4)?.try_into().ok()?));
    let offset = dword(bytes.get(4..)?)? as usize;
    if word(bytes.get(2..)?)? != 42 || offset < 8 {
        return None;
    }
    let root = bytes.get(offset..)?;
    let count = usize::from(word(root)?);
    if count > 512 {
        return None;
    }
    let mut tags = BTreeMap::new();
    for entry in root.get(2..2 + count * 12)?.as_chunks::<12>().0 {
        let tag = word(entry)?;
        if !matches!(tag, 256..=259 | 262 | 273 | 274 | 277 | 279 | 284) {
            continue;
        }
        let kind = word(&entry[2..])?;
        let length = dword(&entry[4..])?;
        let value = match (tag, kind, length) {
            (258, 3, 3) => {
                let start = dword(&entry[8..])? as usize;
                for channel in bytes.get(start..)?.get(..6)?.as_chunks::<2>().0 {
                    if word(channel)? != 8 {
                        return None;
                    }
                }
                8
            }
            (258, _, _) => return None,
            (_, 3, 1) => u32::from(word(&entry[8..])?),
            (_, 4, 1) => dword(&entry[8..])?,
            _ => return None,
        };
        if tags.insert(tag, value).is_some() {
            return None;
        }
    }
    let width = *tags.get(&256)?;
    let height = *tags.get(&257)?;
    if !(64..=256).contains(&width)
        || !(48..=192).contains(&height)
        || *tags.get(&258)? != 8
        || *tags.get(&259)? != 1 // no compression
        || *tags.get(&262)? != 2 // RGB
        || *tags.get(&274)? != u32::from(orientation)
        || *tags.get(&277)? != 3
        || tags.get(&284).is_some_and(|&planar| planar != 1)
        || *tags.get(&279)? != width * height * 3
    {
        return None;
    }
    let start = *tags.get(&273)? as usize;
    let payload = bytes.get(start..)?.get(..(width * height * 3) as usize)?;
    RgbImage::from_raw(width, height, payload.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(little: bool) -> Vec<u8> {
        let short = if little {
            u16::to_le_bytes
        } else {
            u16::to_be_bytes
        };
        let long = if little {
            u32::to_le_bytes
        } else {
            u32::to_be_bytes
        };
        let mut data = if little { b"II" } else { b"MM" }.to_vec();
        data.extend(short(42));
        data.extend(long(8));
        let tags = [
            (256, 4, 1, 64),
            (257, 4, 1, 48),
            (258, 3, 3, 144),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, 150),
            (274, 3, 1, 8),
            (277, 3, 1, 3),
            (279, 4, 1, 64 * 48 * 3),
            (284, 3, 1, 1),
        ];
        data.extend(short(tags.len() as u16));
        for (id, kind, count, value) in tags {
            data.extend(short(id));
            data.extend(short(kind));
            data.extend(long(count));
            if kind == 3 && count == 1 {
                data.extend(short(value as u16));
                data.extend([0; 2]);
            } else {
                data.extend(long(value));
            }
        }
        data.resize(144, 0);
        data.extend(short(8).repeat(3));
        data.resize(150 + 64 * 48 * 3, 128);
        data
    }

    #[test]
    fn single_rgb_strip_is_bounded_and_optional() {
        for little in [false, true] {
            let data = fixture(little);
            let thumb = read(&data, 8).unwrap();
            assert_eq!(thumb.dimensions(), (64, 48));
            assert_eq!(thumb.get_pixel(0, 0).0, [128; 3]);
            assert!(read(&data, 1).is_none());
            for end in (0..150).chain([data.len() - 1]) {
                assert!(read(&data[..end], 8).is_none());
            }
            // Bad root offset, IFD size, dimensions, depth, compression,
            // pixel layout, multi-strip data, strip offset or byte count.
            for pos in [4, 8, 18, 30, 42, 54, 66, 74, 78, 114, 126, 144] {
                let mut corrupt = data.clone();
                corrupt[pos..pos + 4].fill(255);
                assert!(read(&corrupt, 8).is_none(), "offset {pos}");
            }
        }
    }
}
